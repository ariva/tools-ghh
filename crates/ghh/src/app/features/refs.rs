//! Refs screen (`Mode::Refs`): local branches, remote branches and tags as
//! lists with their details, a filter, three sort orders and a preview of
//! the selected ref's last commits. Read-only so far (ticket G-0013,
//! phase 1); "merged" and the preview are read on background threads.

use crate::app::App;
use crate::app::editor::line::{LineEdit, edit_line};
use crate::app::models::Mode;
use crate::git::{self, MergeInfo, RefEntry, RefGroup, RefLogLine};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::widgets::ListState;
use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

/// Commits shown in the preview pane.
pub(crate) const PREVIEW_COMMITS: usize = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefSort {
    /// Last update, newest first.
    Updated,
    Name,
    /// Last checked out first (from the reflog), the rest by update.
    Recent,
}

impl RefSort {
    pub fn label(self) -> &'static str {
        match self {
            Self::Updated => "updated",
            Self::Name => "name",
            Self::Recent => "recently checked out",
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Updated => Self::Name,
            Self::Name => Self::Recent,
            Self::Recent => Self::Updated,
        }
    }
}

/// The pane of the Refs screen that takes `j`/`k`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum RefsFocus {
    #[default]
    List,
    Commits,
    Changes,
}

/// Beside the list: the cursor in the commits of the selected ref and the
/// changes of the commit under it.
#[derive(Default)]
pub struct RefsSide {
    pub focus: RefsFocus,
    /// `v` hides the commits and their changes; shown by default.
    pub hidden: bool,
    /// Row of `RefsState::preview` under the cursor.
    pub selected: usize,
    pub changes: Vec<String>,
    /// Short hash of the commit `changes` belongs to.
    pub changes_for: Option<String>,
    pub changes_scroll: usize,
    /// The changes being read, with the commit they are for.
    pub(crate) changes_rx: Option<(String, Receiver<Vec<String>>)>,
}

pub struct RefsState {
    /// Every ref of the repository; `rows` picks from it.
    pub entries: Vec<RefEntry>,
    pub group: RefGroup,
    pub sort: RefSort,
    /// Words that must all appear in name, author or subject.
    pub filter: String,
    /// The filter line is being typed into.
    pub filter_input: bool,
    /// Cursor in `filter`, in characters.
    pub filter_cursor: usize,
    /// Indices into `entries`: the group, filtered and sorted.
    pub rows: Vec<usize>,
    pub list_state: ListState,
    /// Full name of the branch "merged" is measured against.
    pub main: Option<String>,
    /// Full ref name → how it stands against `main`. Fills in the background.
    pub merge: HashMap<String, MergeInfo>,
    /// Branch names, last checked out first.
    pub history: Vec<String>,
    pub preview: Vec<RefLogLine>,
    /// Full name of the ref `preview` belongs to.
    pub preview_for: Option<String>,
    /// First commit drawn; follows the cursor (`side.selected`).
    pub preview_scroll: usize,
    pub side: RefsSide,
    /// When the remotes were last fetched here, if ever.
    pub last_fetch: Option<std::time::SystemTime>,
    merge_rx: Option<Receiver<HashMap<String, MergeInfo>>>,
    /// The preview being read, with the ref it is for.
    preview_rx: Option<(String, Receiver<Vec<RefLogLine>>)>,
}

impl RefsState {
    /// The list is read here (one `for-each-ref`, 24 ms for a thousand
    /// refs on a 568k-commit repository); the expensive columns are not.
    pub fn load(
        repo_path: &Path,
        main_setting: Option<&str>,
        group: RefGroup,
    ) -> git::Result<Self> {
        let mut state = Self {
            entries: git::list_refs(repo_path)?,
            group,
            sort: RefSort::Updated,
            filter: String::new(),
            filter_input: false,
            filter_cursor: 0,
            rows: Vec::new(),
            list_state: ListState::default(),
            main: git::main_branch(repo_path, main_setting),
            merge: HashMap::new(),
            history: git::checkout_history(repo_path),
            preview: Vec::new(),
            preview_for: None,
            preview_scroll: 0,
            side: RefsSide::default(),
            last_fetch: git::last_fetch(repo_path),
            merge_rx: None,
            preview_rx: None,
        };
        state.spawn_merge_info(repo_path);
        state.rebuild_rows();
        state.select_start();
        Ok(state)
    }

    /// A screen with nothing in it, for tests that fill it by hand.
    #[cfg(test)]
    pub(crate) fn empty(group: RefGroup) -> Self {
        Self {
            entries: Vec::new(),
            group,
            sort: RefSort::Updated,
            filter: String::new(),
            filter_input: false,
            filter_cursor: 0,
            rows: Vec::new(),
            list_state: ListState::default(),
            main: None,
            merge: HashMap::new(),
            history: Vec::new(),
            preview: Vec::new(),
            preview_for: None,
            preview_scroll: 0,
            side: RefsSide::default(),
            last_fetch: None,
            merge_rx: None,
            preview_rx: None,
        }
    }

    /// Branches first, tags after: a thousand tags take seconds to count
    /// and nobody should wait for them to see whether a branch is merged.
    fn spawn_merge_info(&mut self, repo_path: &Path) {
        let Some(base) = self.main.clone() else {
            return;
        };
        let repo_path = repo_path.to_path_buf();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for prefixes in [&["refs/heads", "refs/remotes"][..], &["refs/tags"][..]] {
                match git::merge_info(&repo_path, &base, prefixes) {
                    Ok(info) => {
                        if tx.send(info).is_err() {
                            return; // screen closed
                        }
                    }
                    Err(e) => tracing::debug!("merge info for {prefixes:?} failed: {e}"),
                }
            }
        });
        self.merge_rx = Some(rx);
    }

    /// True while "merged" is still being counted for some refs.
    pub fn merge_loading(&self) -> bool {
        self.merge_rx.is_some()
    }

    pub fn selected(&self) -> Option<&RefEntry> {
        let row = self.list_state.selected()?;
        self.entries.get(*self.rows.get(row)?)
    }

    /// Refs of the group before the filter.
    pub fn group_total(&self) -> usize {
        self.entries
            .iter()
            .filter(|entry| entry.group == self.group)
            .count()
    }

    /// Short name of the branch `git switch -` would go to.
    pub fn previous_branch(&self) -> Option<&str> {
        let current = self
            .entries
            .iter()
            .find(|entry| entry.is_head)
            .map(|entry| entry.name.as_str());
        self.history
            .iter()
            .map(String::as_str)
            .find(|name| Some(*name) != current && self.local(name).is_some())
    }

    fn local(&self, name: &str) -> Option<&RefEntry> {
        self.entries
            .iter()
            .find(|entry| entry.group == RefGroup::Local && entry.name == name)
    }

    /// The local branch tracking the remote branch `remote_name`.
    pub fn tracking_local(&self, remote_name: &str) -> Option<&RefEntry> {
        self.entries.iter().find(|entry| {
            entry.group == RefGroup::Local && entry.upstream.as_deref() == Some(remote_name)
        })
    }

    /// Apply group, filter and sort; the cursor stays on its ref when the
    /// ref is still shown, else on the same row.
    pub fn rebuild_rows(&mut self) {
        let keep = self.selected().map(|entry| entry.full_name.clone());
        let row = self.list_state.selected().unwrap_or(0);
        let words: Vec<String> = self
            .filter
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        let mut rows: Vec<usize> = (0..self.entries.len())
            .filter(|&index| {
                let entry = &self.entries[index];
                entry.group == self.group && {
                    let text =
                        format!("{} {} {}", entry.name, entry.author, entry.subject).to_lowercase();
                    words.iter().all(|word| text.contains(word))
                }
            })
            .collect();
        let entries = &self.entries;
        let by_update = |a: &usize, b: &usize| entries[*b].updated.cmp(&entries[*a].updated);
        match self.sort {
            // `for-each-ref` hands the refs over by name already.
            RefSort::Name => {}
            RefSort::Updated => rows.sort_by(by_update),
            RefSort::Recent => {
                let rank = |index: &usize| {
                    self.history
                        .iter()
                        .position(|name| *name == entries[*index].name)
                        .unwrap_or(usize::MAX)
                };
                rows.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| by_update(a, b)));
            }
        }
        self.rows = rows;
        let at = keep
            .and_then(|name| {
                self.rows
                    .iter()
                    .position(|&index| self.entries[index].full_name == name)
            })
            .unwrap_or(row);
        self.select_row(at);
    }

    fn select_row(&mut self, row: usize) {
        let was = self.list_state.selected();
        let to = (!self.rows.is_empty()).then(|| row.min(self.rows.len() - 1));
        self.list_state.select(to);
        if was != to {
            self.preview_scroll = 0;
            self.side.selected = 0;
        }
    }

    /// Select the ref with this full name when the list has it.
    pub(crate) fn select_named(&mut self, full_name: Option<&str>) {
        let row = full_name.and_then(|name| {
            (self.rows.iter()).position(|&index| self.entries[index].full_name == name)
        });
        if let Some(row) = row {
            self.select_row(row);
        }
    }

    /// The checked-out branch when the group shows it, else the first row.
    fn select_start(&mut self) {
        let head = self
            .rows
            .iter()
            .position(|&index| self.entries[index].is_head);
        *self.list_state.offset_mut() = 0;
        self.list_state.select(None);
        self.select_row(head.unwrap_or(0));
    }

    pub fn select_by(&mut self, delta: isize) {
        let row = self.list_state.selected().unwrap_or(0);
        self.select_row(row.saturating_add_signed(delta));
    }

    pub fn set_group(&mut self, group: RefGroup) {
        if self.group != group {
            self.group = group;
            self.rebuild_rows();
            self.select_start();
        }
    }

    /// Move the cursor in the commits of the selected ref.
    pub fn select_commit_by(&mut self, delta: isize) {
        self.side.selected = self
            .side
            .selected
            .saturating_add_signed(delta)
            .min(self.preview.len().saturating_sub(1));
    }

    pub fn scroll_changes(&mut self, delta: isize) {
        let max = self.side.changes.len().saturating_sub(1);
        self.side.changes_scroll = self.side.changes_scroll.saturating_add_signed(delta).min(max);
    }

    /// Show or hide the commits and their changes; the list has the focus
    /// when they go.
    pub fn show_side(&mut self, shown: bool) {
        self.side.hidden = !shown;
        if !shown {
            self.side.focus = RefsFocus::List;
        }
    }

    /// Read the changes of the commit under the cursor when they are not
    /// the ones shown; one at a time, like the preview.
    fn poll_changes(&mut self, repo_path: &Path) {
        if let Some((hash, rx)) = self.side.changes_rx.take() {
            match rx.try_recv() {
                Ok(lines) => {
                    self.side.changes = lines;
                    self.side.changes_for = Some(hash);
                    self.side.changes_scroll = 0;
                }
                Err(TryRecvError::Empty) => self.side.changes_rx = Some((hash, rx)),
                Err(TryRecvError::Disconnected) => {}
            }
        }
        // The commits on screen are those of the selected ref, or nothing
        // is asked: the cursor would name a commit of another ref.
        let current = self.selected().map(|entry| &entry.full_name) == self.preview_for.as_ref();
        let wanted = self
            .preview
            .get(self.side.selected)
            .filter(|_| current)
            .map(|commit| commit.short_hash.clone());
        if self.side.hidden || self.side.changes_rx.is_some() || wanted == self.side.changes_for {
            return;
        }
        let Some(hash) = wanted else {
            self.side.changes.clear();
            self.side.changes_for = None;
            return;
        };
        let (repo_path, rev) = (repo_path.to_path_buf(), hash.clone());
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let lines = match git::changes_text(&repo_path, &git::ChangesOf::Commit(rev)) {
                Ok(text) => text.lines().map(String::from).collect(),
                Err(e) => vec!["The changes cannot be shown.".into(), e.to_string()],
            };
            let _ = tx.send(lines);
        });
        self.side.changes_rx = Some((hash, rx));
    }

    /// Take what the background threads finished and start the preview of
    /// the selected ref when it is not the one shown. One preview is read
    /// at a time, so holding `j` reads the row the cursor stops on, not
    /// every row it passes.
    pub fn poll(&mut self, repo_path: &Path) {
        if let Some(rx) = self.merge_rx.take() {
            loop {
                match rx.try_recv() {
                    Ok(info) => self.merge.extend(info),
                    Err(TryRecvError::Empty) => {
                        self.merge_rx = Some(rx);
                        break;
                    }
                    Err(TryRecvError::Disconnected) => break,
                }
            }
        }
        if let Some((name, rx)) = self.preview_rx.take() {
            match rx.try_recv() {
                Ok(lines) => {
                    self.preview = lines;
                    self.preview_for = Some(name);
                    self.select_commit_by(0);
                }
                Err(TryRecvError::Empty) => self.preview_rx = Some((name, rx)),
                Err(TryRecvError::Disconnected) => {}
            }
        }
        let wanted = self.selected().map(|entry| entry.full_name.clone());
        if self.preview_rx.is_none() && wanted != self.preview_for {
            match wanted {
                Some(name) => self.spawn_preview(repo_path, name),
                None => {
                    self.preview.clear();
                    self.preview_for = None;
                }
            }
        }
        self.poll_changes(repo_path);
    }

    fn spawn_preview(&mut self, repo_path: &Path, full_name: String) {
        let (repo_path, base, name) = (
            repo_path.to_path_buf(),
            self.main.clone(),
            full_name.clone(),
        );
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let lines = git::ref_log(&repo_path, &name, base.as_deref(), PREVIEW_COMMITS)
                .inspect_err(|e| tracing::debug!("preview of {name} failed: {e}"))
                .unwrap_or_default();
            let _ = tx.send(lines);
        });
        self.preview_rx = Some((full_name, rx));
    }
}

// ── App impl: refs screen ─────────────────────────────────────────────────────

impl App {
    pub(crate) fn enter_refs(&mut self, group: RefGroup) {
        let main_setting = self.settings.resolved.main_branch.clone();
        match RefsState::load(&self.repo_path, main_setting.as_deref(), group) {
            Ok(state) => {
                self.status_message = Some(refs_status(&state));
                self.refs = Some(state);
                self.nav.push(Mode::Refs);
                self.sync_refs_side();
                self.recall_refs();
            }
            Err(e) => self.status_message = Some(format!("Error loading branches and tags: {e}")),
        }
    }

    /// Local branches, remote branches and tags each have their own `v`:
    /// the one screen behind the three takes that of the list it shows.
    /// Called when the screen opens and when it changes to another list.
    pub(crate) fn sync_refs_side(&mut self) {
        if let Some(refs) = self.refs.as_mut() {
            let shown = *self.side_panes.of_refs(refs.group);
            refs.show_side(shown);
        }
    }

    /// Context menu of the commit list: open the Refs screen on a branch or
    /// tag that points at the selected commit.
    pub(crate) fn show_refs_at_selected_commit(&mut self) {
        let Some(hash) = self.selected_commit().map(|commit| commit.hash.clone()) else {
            return;
        };
        let at_commit = |group| {
            git::list_refs(&self.repo_path)
                .unwrap_or_default()
                .into_iter()
                .find(|entry| entry.group == group && entry.hash == hash)
        };
        let Some(found) = [RefGroup::Local, RefGroup::Remote, RefGroup::Tag]
            .into_iter()
            .find_map(at_commit)
        else {
            self.status_message = Some("No branch or tag points at this commit.".into());
            return;
        };
        self.enter_refs(found.group);
        if let Some(refs) = self.refs.as_mut()
            && let Some(row) = refs
                .rows
                .iter()
                .position(|&index| refs.entries[index].full_name == found.full_name)
        {
            refs.select_row(row);
        }
    }

    /// The filter line of the Refs screen is being typed into: letters are
    /// text there, not keys (`h`, `q`, `D`).
    pub(crate) fn refs_filter_input(&self) -> bool {
        matches!(self.mode(), Mode::Refs)
            && self.refs.as_ref().is_some_and(|refs| refs.filter_input)
    }

    /// Once per main loop turn while the screen is open.
    pub(crate) fn maybe_poll_refs(&mut self) {
        if let Some(refs) = self.refs.as_mut() {
            refs.poll(&self.repo_path);
        }
    }

    pub(crate) fn handle_refs(&mut self, key: KeyEvent) -> bool {
        let regions = self.refs_regions();
        let Some(refs) = self.refs.as_mut() else {
            self.nav.reset(Mode::Normal);
            return false;
        };
        if refs.filter_input {
            match key.code {
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return true,
                KeyCode::Enter => refs.filter_input = false,
                KeyCode::Esc => {
                    refs.filter_input = false;
                    refs.filter.clear();
                    refs.filter_cursor = 0;
                    refs.rebuild_rows();
                }
                KeyCode::Down => refs.select_by(1),
                KeyCode::Up => refs.select_by(-1),
                // The rest edits the line: arrows, Home, End, Delete, typing.
                _ => {
                    let edit = edit_line(&mut refs.filter, &mut refs.filter_cursor, key);
                    if edit == LineEdit::Changed {
                        refs.rebuild_rows();
                    }
                }
            }
            return false;
        }
        if self.handle_view_key(key) {
            return false;
        }
        let Some(refs) = self.refs.as_mut() else {
            return false;
        };
        // The side panes are there when shown and the terminal is wide enough.
        let side = regions.filter(|(_, commits, _, _)| commits.width > 0);
        if side.is_none() {
            refs.side.focus = RefsFocus::List;
        }
        let page_of = |rect| crate::app::layout::pane_page_step(rect) as isize;
        let changes_page = side.map_or(10, |(_, _, changes, _)| page_of(changes));
        let page = match (refs.side.focus, regions) {
            (RefsFocus::List, Some((list, ..))) => page_of(list),
            (RefsFocus::Commits, Some((_, commits, ..))) => page_of(commits),
            (RefsFocus::Changes, _) => changes_page,
            _ => 10,
        };
        // One rule in every view: j/k, PgUp/PgDn, p/P, g/G and Home/End
        // drive the pane that has the focus.
        let step = |refs: &mut RefsState, delta: isize| match refs.side.focus {
            RefsFocus::List => refs.select_by(delta),
            RefsFocus::Commits => refs.select_commit_by(delta),
            RefsFocus::Changes => refs.scroll_changes(delta),
        };
        match key.code {
            KeyCode::Char('q') => return true,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return true,
            KeyCode::Esc | KeyCode::Backspace => {
                if refs.side.focus != RefsFocus::List {
                    refs.side.focus = RefsFocus::List;
                } else if !refs.filter.is_empty() {
                    refs.filter.clear();
                    refs.rebuild_rows();
                } else {
                    self.remember_refs();
                    self.refs = None;
                    self.nav.pop();
                    self.status_message = None;
                }
            }
            KeyCode::Char('v') => {
                let shown = self.side_panes.of_refs(refs.group);
                *shown = !*shown;
                refs.show_side(*shown);
            }
            KeyCode::Tab | KeyCode::BackTab if side.is_some() => {
                let order = [RefsFocus::List, RefsFocus::Commits, RefsFocus::Changes];
                let at = order.iter().position(|f| *f == refs.side.focus).unwrap_or(0);
                let to = if key.code == KeyCode::Tab { at + 1 } else { at + 2 };
                refs.side.focus = order[to % 3];
            }
            KeyCode::Down | KeyCode::Char('j') => step(refs, 1),
            KeyCode::Up | KeyCode::Char('k') => step(refs, -1),
            KeyCode::PageDown | KeyCode::Char('p') => step(refs, page),
            KeyCode::PageUp | KeyCode::Char('P') => step(refs, -page),
            KeyCode::Home | KeyCode::Char('g') => step(refs, isize::MIN),
            KeyCode::End | KeyCode::Char('G') => step(refs, isize::MAX),
            KeyCode::Char('/') => {
                refs.filter_input = true;
                refs.filter_cursor = refs.filter.chars().count();
                refs.side.focus = RefsFocus::List;
            }
            KeyCode::Char('o') => {
                refs.sort = refs.sort.next();
                refs.rebuild_rows();
                self.status_message = Some(format!("Sorted by: {}.", refs.sort.label()));
            }
            KeyCode::Char('y') => {
                if let Some(name) = refs.selected().map(|entry| entry.name.clone()) {
                    let copied = self.write_clipboard_text(&name);
                    self.status_message = Some(if copied {
                        format!("Copied: {name}")
                    } else {
                        "Clipboard unavailable.".into()
                    });
                }
            }
            KeyCode::Char('r') => {
                self.reload_refs();
                self.status_message = Some("Branches and tags reloaded.".into());
            }
            KeyCode::Enter => self.switch_to_selected_ref(),
            KeyCode::Char('n') => self.ask_new_branch(),
            KeyCode::Char('t') => self.ask_new_tag(),
            KeyCode::Char('R') => self.ask_rename_branch(),
            KeyCode::Char('d') => self.ask_delete_branch(),
            KeyCode::Char('^') => self.ask_upstream(),
            KeyCode::Char('w') => self.ask_push(),
            KeyCode::Char('X') => self.ask_delete_on_remote(),
            _ => {}
        }
        false
    }

    /// Read the lists again; group, filter, sort and the cursor's ref stay.
    pub(crate) fn reload_refs(&mut self) {
        let Some(old) = self.refs.take() else {
            return;
        };
        let main_setting = self.settings.resolved.main_branch.clone();
        match RefsState::load(&self.repo_path, main_setting.as_deref(), old.group) {
            Ok(mut state) => {
                let keep = old.selected().map(|entry| entry.full_name.clone());
                state.sort = old.sort;
                state.filter = old.filter;
                state.rebuild_rows();
                if let Some(row) = keep.and_then(|name| {
                    state
                        .rows
                        .iter()
                        .position(|&index| state.entries[index].full_name == name)
                }) {
                    state.select_row(row);
                }
                self.refs = Some(state);
            }
            Err(e) => {
                self.status_message = Some(format!("Reload error: {e}"));
                self.refs = Some(old);
            }
        }
    }
}

/// "On main. Previous: topic." — where the repository stands.
fn refs_status(state: &RefsState) -> String {
    let on = match state.entries.iter().find(|entry| entry.is_head) {
        Some(head) => format!("On {}.", head.name),
        None => "Detached HEAD.".to_string(),
    };
    match state.previous_branch() {
        Some(previous) => format!("{on} Previous: {previous}."),
        None => on,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(group: RefGroup, name: &str, updated: i64, author: &str) -> RefEntry {
        let prefix = match group {
            RefGroup::Local => "refs/heads/",
            RefGroup::Remote => "refs/remotes/",
            RefGroup::Tag => "refs/tags/",
        };
        RefEntry {
            group,
            name: name.into(),
            full_name: format!("{prefix}{name}"),
            hash: "0".repeat(40),
            updated,
            updated_text: "2026-11-25 23:29".into(),
            author: author.into(),
            subject: format!("work on {name}"),
            upstream: None,
            upstream_ahead_behind: None,
            upstream_gone: false,
            is_head: name == "main",
            annotated: false,
            worktree: None,
        }
    }

    pub(crate) fn state() -> RefsState {
        let mut state = RefsState {
            entries: vec![
                entry(RefGroup::Local, "fix/crash", 10, "Summer"),
                entry(RefGroup::Local, "main", 30, "Arunas"),
                entry(RefGroup::Local, "search", 20, "Ned"),
                entry(RefGroup::Local, "search-ui", 5, "Ned"),
                entry(RefGroup::Remote, "origin/main", 30, "Arunas"),
                entry(RefGroup::Tag, "v1", 1, "Arunas"),
            ],
            group: RefGroup::Local,
            sort: RefSort::Updated,
            filter: String::new(),
            filter_input: false,
            filter_cursor: 0,
            rows: Vec::new(),
            list_state: ListState::default(),
            main: Some("refs/heads/main".into()),
            merge: HashMap::new(),
            history: vec!["main".into(), "search-ui".into(), "gone-branch".into()],
            preview: Vec::new(),
            preview_for: None,
            preview_scroll: 0,
            side: RefsSide::default(),
            last_fetch: None,
            merge_rx: None,
            preview_rx: None,
        };
        state.rebuild_rows();
        state.select_start();
        state
    }

    fn names(state: &RefsState) -> Vec<&str> {
        state
            .rows
            .iter()
            .map(|&index| state.entries[index].name.as_str())
            .collect()
    }

    #[test]
    fn rows_follow_group_and_sort() {
        let mut state = state();
        assert_eq!(names(&state), ["main", "search", "fix/crash", "search-ui"]);
        assert_eq!(state.selected().unwrap().name, "main", "starts on HEAD");
        state.sort = RefSort::Name;
        state.rebuild_rows();
        assert_eq!(names(&state), ["fix/crash", "main", "search", "search-ui"]);
        assert_eq!(
            state.selected().unwrap().name,
            "main",
            "cursor kept on its ref"
        );
        state.sort = RefSort::Recent;
        state.rebuild_rows();
        assert_eq!(names(&state), ["main", "search-ui", "search", "fix/crash"]);

        state.set_group(RefGroup::Tag);
        assert_eq!(names(&state), ["v1"]);
        assert_eq!(state.group_total(), 1);
    }

    #[test]
    fn filter_needs_every_word_in_name_author_or_subject() {
        let mut state = state();
        state.filter = "SEARCH ned".into();
        state.rebuild_rows();
        assert_eq!(names(&state), ["search", "search-ui"]);
        state.filter = "search ui".into();
        state.rebuild_rows();
        assert_eq!(names(&state), ["search-ui"]);
        state.filter = "nothing-like-this".into();
        state.rebuild_rows();
        assert!(state.rows.is_empty() && state.selected().is_none());
        state.filter.clear();
        state.rebuild_rows();
        assert_eq!(state.rows.len(), 4);
        assert!(state.selected().is_some());
    }

    #[test]
    fn selection_stops_at_both_ends() {
        let mut state = state();
        state.select_by(isize::MAX);
        assert_eq!(state.selected().unwrap().name, "search-ui");
        state.select_by(isize::MIN);
        assert_eq!(state.selected().unwrap().name, "main");
    }

    #[test]
    fn previous_branch_skips_the_current_and_deleted_ones() {
        let state = state();
        assert_eq!(state.previous_branch(), Some("search-ui"));
        assert_eq!(refs_status(&state), "On main. Previous: search-ui.");
    }

    /// The commits of the selected branch have a cursor; the changes under
    /// them are those of the commit it is on. v hides both.
    #[test]
    fn commit_cursor_and_its_changes() {
        use crate::git::refs::testing::repo;
        let dir = repo("refs-side");
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        app.enter_refs(RefGroup::Local);
        let row = {
            let refs = app.refs.as_ref().unwrap();
            let at = |index: &usize| refs.entries[*index].name == "topic";
            refs.rows.iter().position(at).unwrap()
        };
        let refs = app.refs.as_mut().unwrap();
        refs.select_row(row);
        // Both panes are read in the background: wait for the cursor's commit.
        let read = |refs: &mut RefsState| -> String {
            for _ in 0..500 {
                refs.poll(&dir);
                let wanted = refs.preview.get(refs.side.selected).map(|c| &c.short_hash);
                if wanted.is_some() && wanted == refs.side.changes_for.as_ref() {
                    return refs.side.changes.join("\n");
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("changes never read");
        };
        let newest = read(refs);
        assert!(newest.contains("topic two") && newest.contains("+topic two"), "{newest}");
        refs.select_commit_by(1);
        let older = read(refs);
        assert!(older.contains("topic one") && older.contains("+topic one"), "{older}");
        // The cursor stops at the last commit and the changes at their last line.
        refs.select_commit_by(isize::MAX);
        assert_eq!(refs.side.selected, refs.preview.len() - 1);
        refs.scroll_changes(isize::MAX);
        assert_eq!(refs.side.changes_scroll, refs.side.changes.len() - 1);
        // Another branch: back to its newest commit.
        refs.select_by(if row == 0 { 1 } else { -1 });
        assert_eq!(refs.side.selected, 0);

        // v hides the panes: nothing is read for them, the focus is the list.
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        app.handle_refs(key(KeyCode::Char('v')));
        let refs = app.refs.as_mut().unwrap();
        assert!(refs.side.hidden);
        refs.side.changes_for = None;
        refs.side.changes_rx = None;
        refs.poll(&dir);
        assert!(refs.side.changes_rx.is_none());
        app.handle_refs(key(KeyCode::Tab));
        assert_eq!(app.refs.as_ref().unwrap().side.focus, RefsFocus::List);
        app.handle_refs(key(KeyCode::Char('v')));
        assert!(!app.refs.as_ref().unwrap().side.hidden);
        // Tab walks list, commits, changes where the terminal has room
        // for the panes; Esc goes back to the list, not out of the screen.
        if app.refs_regions().is_some_and(|(_, commits, ..)| commits.width > 0) {
            let focus = |app: &App| app.refs.as_ref().unwrap().side.focus;
            app.handle_refs(key(KeyCode::Tab));
            assert_eq!(focus(&app), RefsFocus::Commits);
            app.handle_refs(key(KeyCode::Tab));
            assert_eq!(focus(&app), RefsFocus::Changes);
            app.handle_refs(key(KeyCode::Esc));
            assert_eq!(focus(&app), RefsFocus::List);
            assert!(app.refs.is_some());
        }
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// `B` opens the screen on a real repository; typing into the filter
    /// types, also the letters that are keys elsewhere.
    #[test]
    fn filter_input_takes_letters_as_text() {
        let dir = std::env::temp_dir().join(format!("ghh-refs-keys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(dir.clone(), true);
        app.refs = Some(state());
        app.nav.push(Mode::Refs);
        let key = |c: char| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        assert!(!app.refs_filter_input());
        app.handle_refs(key('/'));
        assert!(app.refs_filter_input());
        assert!(!app.can_open_help(), "h is a letter in the filter");
        for c in "qh".chars() {
            assert!(!app.handle_refs(key(c)), "q does not quit while typing");
        }
        assert_eq!(app.refs.as_ref().unwrap().filter, "qh");
        // The line has a cursor: arrows, Home, End and Delete edit the
        // text in place, the list follows, and the arrows change no view.
        let press = |app: &mut App, code| {
            app.handle_refs(KeyEvent::new(code, KeyModifiers::NONE));
        };
        for code in [KeyCode::Backspace, KeyCode::Backspace] {
            press(&mut app, code);
        }
        for c in "serch".chars() {
            app.handle_refs(key(c));
        }
        for _ in 0..3 {
            press(&mut app, KeyCode::Left);
        }
        app.handle_refs(key('a'));
        let refs = app.refs.as_ref().unwrap();
        assert_eq!((refs.filter.as_str(), refs.filter_cursor), ("search", 3));
        assert_eq!(refs.rows.len(), 2, "feature/search, search-ui");
        assert!(matches!(app.mode(), Mode::Refs) && refs.group == RefGroup::Local);
        press(&mut app, KeyCode::Home);
        press(&mut app, KeyCode::Delete);
        press(&mut app, KeyCode::End);
        app.handle_refs(key('!'));
        let refs = app.refs.as_ref().unwrap();
        assert_eq!((refs.filter.as_str(), refs.filter_cursor), ("earch!", 6));
        assert_eq!(refs.rows.len(), 0);
        // Kept with Enter, / goes on at its end; pasted text lands at the cursor.
        press(&mut app, KeyCode::Enter);
        app.handle_refs(key('/'));
        assert_eq!(app.refs.as_ref().unwrap().filter_cursor, 6);
        press(&mut app, KeyCode::Home);
        assert!(app.can_paste_here());
        app.handle_paste("s\n".into());
        press(&mut app, KeyCode::End);
        press(&mut app, KeyCode::Backspace);
        let refs = app.refs.as_ref().unwrap();
        assert_eq!((refs.filter.as_str(), refs.rows.len()), ("search", 2));

        app.handle_refs(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        let refs = app.refs.as_ref().unwrap();
        assert!(refs.filter.is_empty() && !refs.filter_input);
        assert_eq!(refs.rows.len(), 4);

        // Esc with nothing to clear leaves the screen.
        app.handle_refs(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.refs.is_none() && matches!(app.mode(), Mode::Normal));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

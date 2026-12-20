//! Reflog view (`Mode::Reflog`): where HEAD, a branch or the stash ref
//! has been, newest first; the changes of the entry under the cursor
//! beside the list, its details at the bottom. From an entry: a branch
//! or a tag there, a cherry-pick, a switch, the checked-out branch put
//! back to it.

use crate::app::App;
use crate::app::editor::line::{LineEdit, edit_line};
use crate::app::features::debug_log::changes_of;
use crate::app::features::diff_files::{DiffFiles, SideFocus};
use crate::app::features::ref_actions::{PendingSwitch, RefOp, SwitchTarget};
use crate::app::models::{ConfirmAction, ContextMenuAction, Mode};
use crate::events::timed;
use crate::git::{self, ChangesOf, ReflogEntry};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::widgets::ListState;
use std::collections::HashSet;
use std::path::Path;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

/// How long the cursor rests on an entry before its changes are read:
/// a held `j` reads none on the way.
const REST: Duration = Duration::from_millis(120);

/// The ref the view opens on.
const HEAD: &str = "HEAD";
const STASH: &str = "refs/stash";

/// What the Changes pane was read for: the commit of an entry, or what
/// the entry changed (the commit before it against its own).
type ChangesKey = (String, Option<String>);

/// What the Reflog view shows.
pub struct ReflogState {
    /// `HEAD`, `refs/heads/<branch>` or `refs/stash`.
    pub ref_name: String,
    /// Every entry read, newest first.
    pub all: Vec<ReflogEntry>,
    /// The rows on screen: indices into `all` the filter leaves.
    pub rows: Vec<usize>,
    pub list_state: ListState,
    /// Commits of the entries that no ref reaches. `None`: not known yet.
    pub lost: Option<HashSet<String>>,
    /// The answer to "which are lost", while git still looks.
    lost_rx: Option<Receiver<git::Result<HashSet<String>>>>,
    /// Only the entries whose commit is lost are rows.
    pub only_lost: bool,
    /// Words that must all be in an entry's line.
    pub filter: String,
    /// Cursor in the filter, in characters.
    pub filter_cursor: usize,
    /// The filter is being typed.
    pub filter_input: bool,
    /// The Changes pane shows what the entry changed (before → after)
    /// in place of the changes of its commit.
    pub entry_diff: bool,
    /// The changes of the entry under the cursor, or one line that says
    /// why there are none.
    pub diff_lines: Vec<String>,
    /// First line shown of them, or of the picked file's part.
    pub diff_scroll: usize,
    /// The files of the changes and the one picked in the Files column.
    pub files: DiffFiles,
    /// What `diff_lines` was read for.
    changes_for: Option<ChangesKey>,
    /// A reading on its way, and what it is for.
    changes_rx: Option<(ChangesKey, Receiver<Vec<String>>)>,
    /// When the cursor came to its row.
    moved_at: Instant,
    /// The pane the movement keys drive (Tab).
    pub focus: SideFocus,
    /// `v`: the files and changes are not shown, and not read.
    pub hide_changes: bool,
}

/// The name of that reading in the debug log.
const ONLY_REFLOG: &str = "which commits only the reflog has";

impl ReflogState {
    /// The reflog of `ref_name`, the newest entry selected. Which
    /// commits are lost is asked beside the UI: `poll` takes the answer.
    pub fn new(repo_path: &Path, ref_name: &str) -> git::Result<Self> {
        let all = git::reflog_entries(repo_path, ref_name, git::REFLOG_LIMIT)?;
        let mut state = Self {
            ref_name: ref_name.to_string(),
            all,
            rows: Vec::new(),
            list_state: ListState::default(),
            lost: None,
            lost_rx: None,
            only_lost: false,
            filter: String::new(),
            filter_cursor: 0,
            filter_input: false,
            entry_diff: false,
            diff_lines: Vec::new(),
            diff_scroll: 0,
            files: DiffFiles::default(),
            changes_for: None,
            changes_rx: None,
            // The first entry is shown at once.
            moved_at: Instant::now() - REST,
            focus: SideFocus::List,
            hide_changes: false,
        };
        state.ask_lost(repo_path);
        state.refresh_rows();
        Ok(state)
    }

    /// The view for a test or a drawing: these entries, nothing read.
    #[cfg(test)]
    pub fn of(ref_name: &str, all: Vec<ReflogEntry>, lost: HashSet<String>) -> Self {
        let mut state = Self {
            ref_name: ref_name.to_string(),
            all,
            rows: Vec::new(),
            list_state: ListState::default(),
            lost: Some(lost),
            lost_rx: None,
            only_lost: false,
            filter: String::new(),
            filter_cursor: 0,
            filter_input: false,
            entry_diff: false,
            diff_lines: Vec::new(),
            diff_scroll: 0,
            files: DiffFiles::default(),
            changes_for: None,
            changes_rx: None,
            moved_at: Instant::now(),
            focus: SideFocus::List,
            hide_changes: false,
        };
        state.refresh_rows();
        state
    }

    /// Start looking for the commits no ref reaches.
    fn ask_lost(&mut self, repo_path: &Path) {
        let hashes: Vec<String> =
            self.all.iter().map(|entry| entry.hash.clone()).collect::<HashSet<_>>().into_iter().collect();
        let (tx, rx) = channel();
        let repo = repo_path.to_path_buf();
        std::thread::spawn(move || {
            let _ = tx.send(timed(ONLY_REFLOG.into(), || git::lost_commits(&repo, &hashes)));
        });
        self.lost_rx = Some(rx);
    }

    /// How the titles and messages name the ref: `HEAD`, `main`, `stash`.
    pub fn ref_label(&self) -> &str {
        self.ref_name
            .strip_prefix("refs/heads/")
            .or_else(|| self.ref_name.strip_prefix("refs/"))
            .unwrap_or(&self.ref_name)
    }

    /// The commit of the entry is one no ref reaches.
    pub fn is_lost(&self, entry: &ReflogEntry) -> bool {
        self.lost.as_ref().is_some_and(|lost| lost.contains(&entry.hash))
    }

    /// Entries whose commit is lost.
    pub fn lost_count(&self) -> usize {
        self.all.iter().filter(|entry| self.is_lost(entry)).count()
    }

    /// Apply the filter and `only_lost`. The cursor stays on its entry
    /// when that is still a row, else it goes to the first row.
    pub(crate) fn refresh_rows(&mut self) {
        let kept = self.list_state.selected().and_then(|row| self.rows.get(row).copied());
        let words: Vec<String> = self.filter.split_whitespace().map(str::to_lowercase).collect();
        self.rows = (self.all.iter().enumerate())
            .filter(|(_, entry)| !self.only_lost || self.is_lost(entry))
            .filter(|(_, entry)| {
                let text = format!(
                    "{} {} {} {} {} {}",
                    entry.selector, entry.date, entry.kind, entry.text, entry.hash, entry.subject
                )
                .to_lowercase();
                words.iter().all(|word| text.contains(word))
            })
            .map(|(index, _)| index)
            .collect();
        let at = kept.and_then(|kept| self.rows.iter().position(|row| *row == kept));
        self.list_state.select(at.or((!self.rows.is_empty()).then_some(0)));
        if at.is_none() {
            self.moved();
        }
    }

    /// The entry under the cursor.
    pub fn selected(&self) -> Option<&ReflogEntry> {
        self.all.get(*self.rows.get(self.list_state.selected()?)?)
    }

    /// Move the cursor by `delta` rows, stopping at the first and last.
    pub fn select_by(&mut self, delta: isize) {
        let Some(last) = self.rows.len().checked_sub(1) else {
            return;
        };
        let row = self.list_state.selected().unwrap_or(0);
        self.select_row(row.saturating_add_signed(delta).min(last));
    }

    /// Put the cursor on row `row`, when there is one.
    pub fn select_row(&mut self, row: usize) {
        if row < self.rows.len() && self.list_state.selected() != Some(row) {
            self.list_state.select(Some(row));
            self.moved();
        }
    }

    /// The cursor is on another entry: its changes are read once it rests.
    fn moved(&mut self) {
        self.moved_at = Instant::now();
    }

    /// What the Changes pane has to show for the entry under the cursor.
    fn wanted(&self) -> Option<ChangesKey> {
        let entry = self.selected()?;
        Some((entry.hash.clone(), self.entry_diff.then(|| entry.previous.clone()).flatten()))
    }

    /// `v`, or the setting: show or hide the panes beside the list. The
    /// keys stay with the list while they are hidden.
    pub fn show_changes(&mut self, show: bool) {
        self.hide_changes = !show;
        if !show {
            self.focus = SideFocus::List;
        }
    }

    /// The changes on screen are those of the entry under the cursor.
    pub fn changes_ready(&self) -> bool {
        self.changes_for == self.wanted()
    }

    /// What is being read now, for the debug log: the changes of an entry,
    /// and which commits only the reflog has.
    pub(crate) fn being_read(&self) -> [Option<String>; 2] {
        [
            self.changes_rx.as_ref().map(|((hash, _), _)| changes_of(hash)),
            self.lost_rx.as_ref().map(|_| ONLY_REFLOG.to_string()),
        ]
    }

    /// Once per main loop turn: take the answers that came, and start
    /// reading the changes of the entry the cursor rests on.
    pub fn poll(&mut self, repo_path: &Path) {
        if let Some(rx) = self.lost_rx.take() {
            match rx.try_recv() {
                Ok(lost) => {
                    // No answer: nothing is marked, as before it came.
                    self.lost = Some(lost.unwrap_or_default());
                    if self.only_lost {
                        self.refresh_rows();
                    }
                }
                Err(TryRecvError::Empty) => self.lost_rx = Some(rx),
                Err(TryRecvError::Disconnected) => self.lost = Some(HashSet::new()),
            }
        }
        // Hidden: nothing is read. `changes_for` stays, so what was read
        // is there again, and the rest is read once the panes are back.
        if self.hide_changes {
            return;
        }
        let wanted = self.wanted();
        if let Some((key, rx)) = self.changes_rx.take() {
            match rx.try_recv() {
                // An answer for an entry the cursor has left is dropped.
                Ok(lines) if Some(&key) == wanted.as_ref() => {
                    self.files.set(&lines);
                    self.diff_lines = lines;
                    self.diff_scroll = 0;
                    self.changes_for = Some(key);
                }
                Ok(_) | Err(TryRecvError::Disconnected) => {}
                Err(TryRecvError::Empty) => self.changes_rx = Some((key, rx)),
            }
        }
        if self.changes_for == wanted {
            return;
        }
        let Some(key) = wanted else {
            self.diff_lines.clear();
            self.files.clear();
            self.changes_for = None;
            return;
        };
        let reading = self.changes_rx.as_ref().is_some_and(|(of, _)| *of == key);
        if reading || self.moved_at.elapsed() < REST {
            return;
        }
        let (tx, rx) = channel();
        let (repo, of) = (repo_path.to_path_buf(), key.clone());
        std::thread::spawn(move || {
            let _ = tx.send(timed(changes_of(&of.0), || changes_lines(&repo, &of)));
        });
        self.changes_rx = Some((key, rx));
    }

    /// The lines the Changes pane shows: all, or the picked file's.
    pub fn shown_lines(&self) -> &[String] {
        self.files.shown(&self.diff_lines)
    }

    /// Scroll the changes by `delta` lines, stopping at the first and last.
    pub fn scroll_diff(&mut self, delta: isize) {
        let max = self.shown_lines().len().saturating_sub(1);
        self.diff_scroll = self.diff_scroll.saturating_add_signed(delta).min(max);
    }
}

/// The text of the Changes pane for `key`: the commit, or what differs
/// between the commit before and it. One line when there is nothing.
fn changes_lines(repo_path: &Path, (hash, before): &ChangesKey) -> Vec<String> {
    let what = match before {
        Some(before) => ChangesOf::Between(before.clone(), hash.clone()),
        None => ChangesOf::Commit(hash.clone()),
    };
    match git::changes_text(repo_path, &what) {
        // Short lines: the pane does not wrap unless asked to.
        Ok(text) if text.trim().is_empty() => vec![
            format!("No file differs between {} and {}.", short(before.as_deref().unwrap_or("")), short(hash)),
            "The entry changed a message, or only moved the ref.".into(),
        ],
        Ok(text) => text.lines().map(String::from).collect(),
        Err(e) => vec![format!("The changes cannot be read: {e}")],
    }
}

/// The first 7 characters of a hash, as shown in messages.
fn short(hash: &str) -> &str {
    &hash[..7.min(hash.len())]
}

/// `1 commit` / `3 commits`.
fn commits(count: usize) -> String {
    format!("{count} commit{}", if count == 1 { "" } else { "s" })
}

impl App {
    /// Open the Reflog view (`6`) on HEAD.
    pub(crate) fn enter_reflog(&mut self) {
        match ReflogState::new(&self.repo_path, HEAD) {
            Ok(mut state) => {
                state.show_changes(self.side_panes.reflog);
                self.status_message = Some(reflog_status(&state, &self.repo_path));
                self.reflog = Some(state);
                self.nav.push(Mode::Reflog);
            }
            Err(e) => self.status_message = Some(format!("Error reading the reflog: {e}")),
        }
    }

    /// Once per main loop turn while the view is open.
    pub(crate) fn maybe_poll_reflog(&mut self) {
        if let Some(view) = self.reflog.as_mut() {
            view.poll(&self.repo_path);
        }
    }

    /// The filter of the Reflog view is being typed: letters are text,
    /// not keys.
    pub(crate) fn reflog_typing(&self) -> bool {
        matches!(self.mode(), Mode::Reflog) && self.reflog.as_ref().is_some_and(|view| view.filter_input)
    }

    /// Read the reflog again, of `ref_name` or of the ref on screen.
    /// Filter, `o`, `d` and the focus stay; the cursor stays on its row
    /// unless the list changed, then it is on the newest entry.
    pub(crate) fn reload_reflog(&mut self, ref_name: Option<&str>) {
        let Some(old) = self.reflog.take() else {
            return;
        };
        let name = ref_name.unwrap_or(&old.ref_name).to_string();
        match ReflogState::new(&self.repo_path, &name) {
            Ok(mut state) => {
                (state.filter, state.filter_cursor) = (old.filter.clone(), old.filter_cursor);
                (state.only_lost, state.entry_diff, state.focus) = (old.only_lost, old.entry_diff, old.focus);
                state.hide_changes = old.hide_changes;
                // Marks of before, until the new answer is there.
                state.lost = old.lost.clone();
                state.refresh_rows();
                if state.all == old.all {
                    state.select_row(old.list_state.selected().unwrap_or(0));
                    *state.list_state.offset_mut() = old.list_state.offset();
                }
                self.reflog = Some(state);
            }
            Err(e) => {
                self.status_message = Some(format!("Error reading the reflog: {e}"));
                self.reflog = Some(old);
            }
        }
    }

    /// `N`: the reflog of the next ref — HEAD, the checked-out branch,
    /// the branch last selected in the Local view, the stash.
    fn next_reflog_ref(&mut self) {
        let repo = self.repo_path.clone();
        let mut names = vec![HEAD.to_string()];
        let branches = [
            git::current_branch(&repo).map(|branch| format!("refs/heads/{branch}")),
            self.refs_memo.local.clone(),
        ];
        for name in branches.into_iter().flatten() {
            if !names.contains(&name) && git::ref_hash(&repo, &name).is_some() {
                names.push(name);
            }
        }
        if git::ref_hash(&repo, STASH).is_some() {
            names.push(STASH.to_string());
        }
        let Some(view) = self.reflog.as_ref() else {
            return;
        };
        if names.len() == 1 {
            self.status_message = Some("Only HEAD has a reflog to show: no branch is checked out.".into());
            return;
        }
        let at = names.iter().position(|name| *name == view.ref_name).unwrap_or(0);
        let next = names[(at + 1) % names.len()].clone();
        self.reload_reflog(Some(&next));
        if let Some(view) = self.reflog.as_mut() {
            view.list_state.select((!view.rows.is_empty()).then_some(0));
            view.moved();
            self.status_message = Some(reflog_status(view, &repo));
        }
    }

    /// Keys of the Reflog view (they are described in `help.rs`).
    /// `true`: quit ghh.
    pub(crate) fn handle_reflog(&mut self, key: KeyEvent) -> bool {
        let Some(view) = self.reflog.as_mut() else {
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
        // The keys every view shares (digits, arrows, U, f, F).
        if self.handle_view_key(key) {
            return false;
        }
        let regions = self.reflog_regions();
        let side = self.files_patch_regions();
        let page_of = |pane: Option<ratatui::layout::Rect>| pane.map_or(10, crate::app::layout::pane_page_step) as isize;
        let pages = [
            page_of(regions.map(|(list, ..)| list)),
            page_of(side.map(|(files, _)| files)),
            page_of(side.map(|(_, patch)| patch)),
        ];
        let Some(view) = self.reflog.as_mut() else {
            return false;
        };
        // The movement keys drive the pane that has the focus.
        let step = |view: &mut ReflogState, delta: isize| match view.focus {
            SideFocus::List => view.select_by(delta),
            SideFocus::Files => view.files.move_row(delta, &mut view.diff_scroll),
            SideFocus::Changes => view.scroll_diff(delta),
        };
        let page = pages[view.focus as usize];
        match key.code {
            KeyCode::Char('q') => return true,
            // Esc goes back one step at a time: the focus to the list,
            // the filter off, all entries again, then out of the view.
            KeyCode::Esc | KeyCode::Backspace if view.focus != SideFocus::List => view.focus = SideFocus::List,
            KeyCode::Esc | KeyCode::Backspace if !view.filter.is_empty() => {
                view.filter.clear();
                view.filter_cursor = 0;
                view.refresh_rows();
            }
            KeyCode::Esc | KeyCode::Backspace if view.only_lost => {
                view.only_lost = false;
                view.refresh_rows();
            }
            KeyCode::Esc | KeyCode::Backspace => self.switch_view_to(1),
            KeyCode::Char('v') => {
                view.show_changes(view.hide_changes);
                self.side_panes.reflog = !view.hide_changes;
            }
            // No panes to go to while they are hidden.
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Enter if view.hide_changes => {}
            KeyCode::Tab | KeyCode::BackTab => view.focus = view.focus.next(key.code == KeyCode::Tab),
            // Into the panes: the files of the entry, then its changes.
            KeyCode::Enter if view.focus != SideFocus::Changes => view.focus = view.focus.next(true),
            KeyCode::Down | KeyCode::Char('j') => step(view, 1),
            KeyCode::Up | KeyCode::Char('k') => step(view, -1),
            KeyCode::PageDown | KeyCode::Char('p') => step(view, page),
            KeyCode::PageUp | KeyCode::Char('P') => step(view, -page),
            KeyCode::Home | KeyCode::Char('g') => step(view, isize::MIN),
            KeyCode::End | KeyCode::Char('G') => step(view, isize::MAX),
            KeyCode::Char('/') => {
                view.filter_input = true;
                view.filter_cursor = view.filter.chars().count();
                view.focus = SideFocus::List;
            }
            KeyCode::Char('O') => {
                if view.lost.is_none() {
                    self.status_message = Some("Still looking for the commits no branch or tag has.".into());
                    return false;
                }
                view.only_lost = !view.only_lost;
                view.refresh_rows();
                self.status_message = Some(match (view.only_lost, view.rows.len()) {
                    (false, _) => "All entries.".to_string(),
                    (true, 0) => "No entry leads to a commit that only the reflog keeps. O: all entries".to_string(),
                    (true, count) => format!(
                        "{count} entr{} to commits only the reflog keeps. O: all entries",
                        if count == 1 { "y leads" } else { "ies lead" }
                    ),
                });
            }
            KeyCode::Char('d') => self.run_reflog_menu_action(ContextMenuAction::ReflogEntryDiff),
            KeyCode::Char('N') => self.next_reflog_ref(),
            KeyCode::Char('r') => {
                self.reload_reflog(None);
                if let Some(view) = self.reflog.as_ref() {
                    self.status_message = Some(format!("Read again. {}", reflog_status(view, &self.repo_path)));
                }
            }
            KeyCode::Char('B') => self.run_reflog_menu_action(ContextMenuAction::ReflogNewBranch),
            KeyCode::Char('T') => self.run_reflog_menu_action(ContextMenuAction::ReflogNewTag),
            KeyCode::Char('c') => self.run_reflog_menu_action(ContextMenuAction::ReflogPick),
            KeyCode::Char('y') => self.run_reflog_menu_action(ContextMenuAction::ReflogCopyHash),
            // The menu of the entry, at the corner of the list.
            KeyCode::Char('.') => {
                if let Some((list, ..)) = regions {
                    self.open_reflog_menu(list.x.saturating_add(1), list.y.saturating_add(1));
                }
            }
            _ => {}
        }
        false
    }

    /// The branch an entry left (`checkout: moving from A to B`) when it
    /// is no branch any more, with the commit it was on: what "make the
    /// branch again" needs.
    fn left_branch(&self, entry: &ReflogEntry) -> Option<(String, String)> {
        let (from, _) = entry.checkout()?;
        // A checkout from a detached HEAD names the commit.
        let is_hash = from.len() >= 7 && from.chars().all(|c| c.is_ascii_hexdigit());
        if is_hash || git::ref_hash(&self.repo_path, &format!("refs/heads/{from}")).is_some() {
            return None;
        }
        Some((from.to_string(), entry.previous.clone()?))
    }

    /// The menu of the entry under the cursor, at cell (`x`, `y`).
    pub(crate) fn open_reflog_menu(&mut self, x: u16, y: u16) {
        let Some(entry) = self.reflog.as_ref().and_then(|view| view.selected()).cloned() else {
            self.status_message = Some("No entry selected.".into());
            return;
        };
        let mut actions = vec![ContextMenuAction::ReflogNewBranch];
        if self.left_branch(&entry).is_some() {
            actions.push(ContextMenuAction::ReflogBranchAgain);
        }
        actions.extend([
            ContextMenuAction::ReflogNewTag,
            ContextMenuAction::ReflogPick,
            ContextMenuAction::ReflogSwitch,
            ContextMenuAction::ReflogShowInList,
            ContextMenuAction::ReflogEntryDiff,
            ContextMenuAction::ReflogCopyHash,
            ContextMenuAction::ReflogCopySelector,
        ]);
        actions.extend(self.copy_diff_entry());
        // On a branch only: a detached HEAD has no branch to put back.
        if git::current_branch(&self.repo_path).is_some() {
            actions.push(ContextMenuAction::ReflogPutBack);
        }
        self.open_context_menu(x, y, actions);
    }

    /// Run an entry of that menu on the reflog entry under the cursor;
    /// the keys of the list that do the same come here too.
    pub(crate) fn run_reflog_menu_action(&mut self, action: ContextMenuAction) {
        let repo = self.repo_path.clone();
        let Some(view) = self.reflog.as_mut() else {
            return;
        };
        let Some(entry) = view.selected().cloned() else {
            self.status_message = Some("No entry selected.".into());
            return;
        };
        if action == ContextMenuAction::ReflogEntryDiff {
            if entry.previous.is_none() {
                self.status_message = Some("The oldest entry read has nothing before it to compare with.".into());
                return;
            }
            // Hidden panes come back showing it: `d` asks to see something.
            if view.hide_changes {
                view.show_changes(true);
                self.side_panes.reflog = true;
                view.entry_diff = true;
            } else {
                view.entry_diff = !view.entry_diff;
            }
            view.moved_at = Instant::now() - REST;
            self.status_message = Some(
                match view.entry_diff {
                    true => "Changes: what each entry changed (the commit before against its own). d: back",
                    false => "Changes: those of the commit of each entry.",
                }
                .into(),
            );
            return;
        }
        // Everything else needs the commit: an entry can outlive it.
        if git::ref_hash(&repo, &entry.hash).is_none() {
            self.status_message = Some(format!("{} is gone: git has removed the commit.", entry.short_hash()));
            return;
        }
        let place = format!("{} \"{}\"", entry.short_hash(), entry.subject);
        match action {
            ContextMenuAction::ReflogNewBranch => self.ask_new_branch_at(place, entry.hash),
            ContextMenuAction::ReflogNewTag => self.ask_new_tag_at(place, entry.hash),
            ContextMenuAction::ReflogBranchAgain => {
                let Some((name, tip)) = self.left_branch(&entry) else {
                    self.status_message = Some("The branch left here still exists.".into());
                    return;
                };
                let summary = git::commit_summary(&repo, &tip).unwrap_or_else(|| short(&tip).to_string());
                self.ask_new_branch_at(summary, tip);
                // The name it had; the popup opens with the cursor at its end.
                if let Some(choice) = self.ref_choice.as_mut() {
                    choice.cursor = name.chars().count();
                    choice.input = Some(("Name".into(), name));
                }
            }
            ContextMenuAction::ReflogPick => {
                let stop = std::sync::atomic::AtomicBool::new(false);
                match git::ref_log(&repo, &entry.hash, None, 1, "", &stop).map(|mut lines| lines.pop()) {
                    Ok(Some(commit)) => self.ask_pick_of(commit, None),
                    Ok(None) => {}
                    Err(e) => self.status_message = Some(format!("Not picked: {e}")),
                }
            }
            ContextMenuAction::ReflogSwitch => self.continue_switch(PendingSwitch {
                target: SwitchTarget::Detached {
                    name: entry.short_hash().to_string(),
                    rev: entry.hash.clone(),
                },
                hash: entry.hash,
                detached_ok: false,
                changes: None,
                discard_ok: false,
            }),
            ContextMenuAction::ReflogShowInList => self.show_in_commit_list(&entry.hash),
            ContextMenuAction::ReflogCopyHash | ContextMenuAction::ReflogCopySelector => {
                let text = match action {
                    ContextMenuAction::ReflogCopyHash => entry.hash,
                    _ => entry.selector,
                };
                self.status_message = Some(match self.write_clipboard_text(&text) {
                    true => format!("Copied: {text}"),
                    false => "Clipboard copy unavailable.".into(),
                });
            }
            ContextMenuAction::ReflogPutBack => self.ask_put_back(&entry),
            _ => {}
        }
    }

    /// Leave the view for the commit list with the cursor on `hash`, or
    /// say that the list does not have it.
    fn show_in_commit_list(&mut self, hash: &str) {
        let Some(index) = self.commit_index.get(hash).copied() else {
            self.status_message = Some(format!(
                "{} is not in the commit list: it is not on what is checked out{}.",
                short(hash),
                if self.history_loading { ", or not read yet" } else { "" }
            ));
            return;
        };
        self.switch_to_bare_view(1);
        self.select_commit_idx(index);
        let found = self.selected_commit().is_some_and(|commit| commit.hash == hash);
        self.status_message = Some(match found {
            true => format!("On {}.", short(hash)),
            false => format!("{} is hidden by the filter or a folded merge of the list.", short(hash)),
        });
    }

    /// "Put the branch back to this entry": the DANGER confirm, or why not.
    fn ask_put_back(&mut self, entry: &ReflogEntry) {
        let repo = self.repo_path.clone();
        if let Some(state) = &self.pull_state {
            self.status_message = Some(state.refusal());
            return;
        }
        if let Some(state) = &self.pick_state {
            self.status_message =
                Some(format!("A {} is unfinished: c continues or cancels it first.", state.operation.verb()));
            return;
        }
        if let Some(operation) = git::operation_in_progress(&repo) {
            self.status_message =
                Some(format!("Cannot move the branch: a {operation} is in progress. Finish or abort it first."));
            return;
        }
        let Some(branch) = git::current_branch(&repo) else {
            self.status_message = Some("Not on a branch (detached HEAD): no branch to put back.".into());
            return;
        };
        let Some(before) = git::ref_hash(&repo, &format!("refs/heads/{branch}")) else {
            return;
        };
        if entry.hash == before {
            self.status_message = Some(format!("{branch} is at {} already.", entry.short_hash()));
            return;
        }
        let leave = git::count_commits(&repo, &[&format!("{}..{before}", entry.hash)]);
        let back = git::count_commits(&repo, &[&format!("{before}..{}", entry.hash)]);
        let fit = |text: String| crate::ui::helpers::truncate(&text, 52);
        let mut lines = vec![
            fit(format!("Put {branch} back to {} ({})?", entry.short_hash(), entry.selector)),
            fit(entry.subject.clone()),
            String::new(),
            fit(format!("{branch} is at {} now.", short(&before))),
        ];
        if leave > 0 {
            lines.push(fit(format!(
                "{} leave{} {branch}; this reflog keeps them.",
                commits(leave),
                if leave == 1 { "s" } else { "" }
            )));
        }
        if back > 0 {
            lines.push(fit(format!("{} come{} back.", commits(back), if back == 1 { "s" } else { "" })));
        }
        lines.extend([
            "Uncommitted changes stay; git refuses when one".into(),
            "of them is in a file the move rewrites.".into(),
            String::new(),
            "U can undo this.".into(),
        ]);
        self.nav.push(Mode::Confirm(
            ConfirmAction::RefOp {
                op: RefOp::PutBack {
                    branch,
                    before,
                    target: entry.hash.clone(),
                },
                lines,
                danger: true,
            },
            false,
        ));
    }

    /// The DANGER confirm was answered Yes: move the branch, record the
    /// undo. Nothing moves when the branch changed since the question.
    pub(crate) fn execute_put_back(&mut self, branch: String, before: String, target: String) {
        let repo = self.repo_path.clone();
        if git::current_branch(&repo).as_deref() != Some(branch.as_str())
            || git::ref_hash(&repo, &format!("refs/heads/{branch}")).as_deref() != Some(before.as_str())
        {
            return self.after_ref_change(format!("{branch} changed since the question. Nothing moved."));
        }
        if let Err(e) = git::reset_keep(&repo, &target) {
            return self.after_ref_change(format!("Not moved, nothing changed: {e}"));
        }
        self.record_rewrite(Some(before), format!("Put back to {}", short(&target)));
        self.after_ref_change(format!("{branch} is back at {}. U: undo", short(&target)));
    }
}

/// What the status row says when the view opens on a ref.
fn reflog_status(view: &ReflogState, repo_path: &Path) -> String {
    let label = view.ref_label();
    match view.all.len() {
        0 if git::is_bare(repo_path) => format!("No reflog of {label}: a bare repository keeps none by default."),
        0 => format!("No reflog of {label}."),
        count => format!(
            "Reflog of {label}: {}{count} entr{}.",
            if count == git::REFLOG_LIMIT { "the newest " } else { "" },
            if count == 1 { "y" } else { "ies" }
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::refs::testing::{commit, repo, run};
    use std::path::PathBuf;

    /// The view open on a repository with the history of the ticket: a
    /// commit on `gone`, back to main, "main work", amended, reset away,
    /// `gone` deleted. The changes and the marks are read.
    fn app(name: &str) -> (App, PathBuf) {
        let dir = repo(name);
        run(&dir, &["checkout", "-q", "-b", "gone"]);
        commit(&dir, "g.txt", "gone work");
        run(&dir, &["checkout", "-q", "main"]);
        commit(&dir, "m.txt", "main work");
        run(&dir, &["commit", "-q", "--amend", "-m", "main work, amended"]);
        run(&dir, &["reset", "-q", "--hard", "HEAD~1"]);
        run(&dir, &["branch", "-q", "-D", "gone"]);
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        press(&mut app, KeyCode::Char('6'));
        settle(&mut app);
        (app, dir)
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    fn press(app: &mut App, code: KeyCode) -> bool {
        app.process_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn status(app: &App) -> &str {
        app.status_message.as_deref().unwrap_or("")
    }

    fn view(app: &App) -> &ReflogState {
        app.reflog.as_ref().unwrap()
    }

    /// Main loop turns until the marks and the changes are there.
    fn settle(app: &mut App) {
        for _ in 0..1000 {
            app.maybe_poll_reflog();
            let view = view(app);
            if view.lost.is_some() && view.changes_ready() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the reflog view did not settle");
    }

    /// Text of the rows on screen.
    fn rows(app: &App) -> Vec<String> {
        let view = view(app);
        view.rows.iter().map(|row| format!("{} {}", view.all[*row].kind, view.all[*row].text)).collect()
    }

    fn head(dir: &Path) -> String {
        git::head_commit_hash(dir).unwrap()
    }

    #[test]
    fn six_opens_the_reflog_of_head_with_the_lost_commits_marked() {
        let (mut app, dir) = app("reflog-open");
        assert!(matches!(app.mode(), Mode::Reflog));
        assert_eq!(app.current_view(), Some(10));
        assert_eq!(
            rows(&app)[..5],
            [
                "reset moving to HEAD~1",
                "commit (amend) main work, amended",
                "commit main work",
                "checkout moving from gone to main",
                "commit gone work"
            ]
        );
        let marked: Vec<bool> = view(&app).all.iter().take(5).map(|entry| view(&app).is_lost(entry)).collect();
        assert_eq!(marked, [false, true, true, false, true]);
        assert_eq!(view(&app).lost_count(), 3);

        // `o`: only those; Esc: all again, then out.
        press(&mut app, KeyCode::Char('O'));
        assert_eq!(rows(&app), ["commit (amend) main work, amended", "commit main work", "commit gone work"]);
        assert!(status(&app).starts_with("3 entries lead"), "{}", status(&app));
        press(&mut app, KeyCode::Esc);
        assert!(rows(&app).len() > 5);
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Normal));
        assert!(app.reflog.is_none());
        cleanup(&dir);
    }

    /// `v` hides the files and changes: nothing is read for them, the
    /// keys stay with the list, the next visit starts hidden too, and `d`
    /// brings them back on what the entry changed.
    #[test]
    fn v_hides_the_panes_and_d_shows_them_again() {
        let (mut app, dir) = app("reflog-hide");
        settle(&mut app);
        let read = view(&app).diff_lines.clone();
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Char('v'));
        assert!(view(&app).hide_changes && !app.side_panes.reflog);
        assert_eq!(view(&app).focus, SideFocus::List, "the keys are back in the list");
        for key in [KeyCode::Tab, KeyCode::Enter] {
            press(&mut app, key);
            assert_eq!(view(&app).focus, SideFocus::List);
        }
        // Another entry: its changes are not read while hidden.
        press(&mut app, KeyCode::Char('j'));
        std::thread::sleep(REST * 2);
        for _ in 0..3 {
            app.maybe_poll_reflog();
        }
        assert_eq!(view(&app).diff_lines, read);
        assert!(!view(&app).changes_ready());

        // Left and opened again: still hidden.
        press(&mut app, KeyCode::Char('1'));
        press(&mut app, KeyCode::Char('6'));
        assert!(view(&app).hide_changes);

        // `d` shows them, on what the entry changed.
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Char('d'));
        assert!(!view(&app).hide_changes && app.side_panes.reflog && view(&app).entry_diff);
        settle(&mut app);
        assert!(view(&app).changes_ready());
        press(&mut app, KeyCode::Char('v'));
        press(&mut app, KeyCode::Char('v'));
        assert!(!view(&app).hide_changes && app.side_panes.reflog);
        cleanup(&dir);
    }

    #[test]
    fn the_panes_show_the_commit_of_the_entry_or_what_the_entry_changed() {
        let (mut app, dir) = app("reflog-panes");
        // The amend: the changes of its commit.
        press(&mut app, KeyCode::Char('j'));
        settle(&mut app);
        let text = view(&app).diff_lines.join("\n");
        assert!(text.contains("main work, amended") && text.contains("m.txt"), "{text}");

        // `d`: the amend changed the message only.
        press(&mut app, KeyCode::Char('d'));
        settle(&mut app);
        assert!(view(&app).diff_lines[0].starts_with("No file differs between"), "{:?}", view(&app).diff_lines);
        // The reset took m.txt away.
        press(&mut app, KeyCode::Char('k'));
        settle(&mut app);
        let text = view(&app).diff_lines.join("\n");
        assert!(text.contains("m.txt") && text.contains("-main work"), "{text}");
        press(&mut app, KeyCode::Char('d'));
        settle(&mut app);
        assert!(!view(&app).entry_diff);

        // Enter and Tab walk the panes, Esc goes back to the list.
        press(&mut app, KeyCode::Enter);
        assert_eq!(view(&app).focus, SideFocus::Files);
        press(&mut app, KeyCode::Enter);
        assert_eq!(view(&app).focus, SideFocus::Changes);
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(view(&app).diff_scroll, 1);
        press(&mut app, KeyCode::Esc);
        assert_eq!(view(&app).focus, SideFocus::List);
        assert!(matches!(app.mode(), Mode::Reflog));
        cleanup(&dir);
    }

    #[test]
    fn the_filter_takes_every_key_and_narrows_the_rows() {
        let (mut app, dir) = app("reflog-filter");
        press(&mut app, KeyCode::Char('/'));
        for c in "amend".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        assert!(app.reflog_typing());
        assert_eq!(rows(&app), ["commit (amend) main work, amended"]);
        press(&mut app, KeyCode::Char('q'));
        assert!(matches!(app.mode(), Mode::Reflog), "q is text");
        press(&mut app, KeyCode::Esc);
        assert!(!app.reflog_typing() && rows(&app).len() > 5);
        cleanup(&dir);
    }

    #[test]
    fn b_goes_through_head_and_the_checked_out_branch() {
        let (mut app, dir) = app("reflog-refs");
        press(&mut app, KeyCode::Char('N'));
        assert_eq!(view(&app).ref_name, "refs/heads/main");
        assert_eq!(view(&app).ref_label(), "main");
        assert!(rows(&app).iter().all(|row| !row.starts_with("checkout")), "{:?}", rows(&app));
        assert!(status(&app).starts_with("Reflog of main:"), "{}", status(&app));
        // No stash here: back to HEAD.
        press(&mut app, KeyCode::Char('N'));
        assert_eq!(view(&app).ref_name, "HEAD");
        // The branch last selected in the Local view is one more stop.
        app.refs_memo.local = Some("refs/heads/topic".into());
        press(&mut app, KeyCode::Char('N'));
        press(&mut app, KeyCode::Char('N'));
        assert_eq!(view(&app).ref_label(), "topic");
        cleanup(&dir);
    }

    /// Run a menu entry on the row that reads `row`.
    fn run_on(app: &mut App, row: &str, action: ContextMenuAction) {
        let at = rows(app).iter().position(|text| text == row).unwrap();
        app.reflog.as_mut().unwrap().select_row(at);
        app.run_reflog_menu_action(action);
    }

    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            press(app, KeyCode::Char(c));
        }
    }

    #[test]
    fn a_branch_a_tag_and_the_deleted_branch_are_made_at_an_entry() {
        let (mut app, dir) = app("reflog-create");
        let lost = view(&app).all[4].hash.clone();
        // `B` on "gone work".
        app.reflog.as_mut().unwrap().select_row(4);
        press(&mut app, KeyCode::Char('B'));
        assert!(matches!(app.mode(), Mode::RefChoice));
        type_text(&mut app, "saved");
        press(&mut app, KeyCode::Enter);
        assert_eq!(git::ref_hash(&dir, "refs/heads/saved"), Some(lost.clone()));
        // The view is read again: the commit is on a branch now.
        settle(&mut app);
        assert!(matches!(app.mode(), Mode::Reflog));
        assert!(!view(&app).is_lost(&view(&app).all[4]));

        press(&mut app, KeyCode::Char('T'));
        type_text(&mut app, "kept");
        press(&mut app, KeyCode::Enter);
        assert_eq!(git::ref_hash(&dir, "refs/tags/kept"), Some(lost.clone()));

        // The checkout that left `gone` offers the branch again, with its name.
        app.reflog.as_mut().unwrap().select_row(3);
        app.open_reflog_menu(1, 1);
        let menu = app.context_menu.take().unwrap();
        assert!(menu.actions.contains(&ContextMenuAction::ReflogBranchAgain));
        app.run_reflog_menu_action(ContextMenuAction::ReflogBranchAgain);
        assert_eq!(app.ref_choice.as_ref().unwrap().input, Some(("Name".into(), "gone".into())));
        press(&mut app, KeyCode::Enter);
        assert_eq!(git::ref_hash(&dir, "refs/heads/gone"), Some(lost));
        // It exists now: not offered a second time.
        app.open_reflog_menu(1, 1);
        assert!(!app.context_menu.take().unwrap().actions.contains(&ContextMenuAction::ReflogBranchAgain));
        // `U` takes the branch away again.
        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(git::ref_hash(&dir, "refs/heads/gone"), None, "{}", status(&app));
        cleanup(&dir);
    }

    #[test]
    fn the_branch_is_put_back_to_an_entry_and_u_returns() {
        let (mut app, dir) = app("reflog-put-back");
        let before = head(&dir);
        let amended = view(&app).all[1].hash.clone();
        run_on(&mut app, "commit (amend) main work, amended", ContextMenuAction::ReflogPutBack);
        let Mode::Confirm(ConfirmAction::RefOp { lines, danger, .. }, yes) = app.mode().clone() else {
            panic!("no question: {}", status(&app));
        };
        assert!(danger && !yes, "DANGER, No preselected");
        assert!(lines[0].starts_with("Put main back to"), "{lines:?}");
        assert!(lines.iter().any(|line| line == "1 commit comes back."), "{lines:?}");
        // No: nothing moved.
        press(&mut app, KeyCode::Enter);
        assert_eq!(head(&dir), before);

        run_on(&mut app, "commit (amend) main work, amended", ContextMenuAction::ReflogPutBack);
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(head(&dir), amended, "{}", status(&app));
        assert_eq!(git::current_branch(&dir).as_deref(), Some("main"));
        assert!(std::fs::read_to_string(dir.join("m.txt")).is_ok(), "the files follow");
        // The move is the newest entry of the view.
        assert!(rows(&app)[0].starts_with("reset moving to"), "{:?}", rows(&app));
        assert!(matches!(app.mode(), Mode::Reflog));

        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(head(&dir), before, "{}", status(&app));

        // Already there, and not on a detached HEAD.
        app.reflog.as_mut().unwrap().select_row(0);
        app.run_reflog_menu_action(ContextMenuAction::ReflogPutBack);
        assert!(status(&app).contains("already"), "{}", status(&app));
        run(&dir, &["checkout", "-q", "--detach"]);
        run_on(&mut app, "commit (amend) main work, amended", ContextMenuAction::ReflogPutBack);
        assert!(status(&app).contains("detached HEAD"), "{}", status(&app));
        app.open_reflog_menu(1, 1);
        assert!(!app.context_menu.take().unwrap().actions.contains(&ContextMenuAction::ReflogPutBack));
        cleanup(&dir);
    }

    #[test]
    fn a_changed_file_in_the_way_refuses_the_move() {
        let (mut app, dir) = app("reflog-refused");
        let before = head(&dir);
        // m.txt comes back with the entry: an untracked one is in the way.
        std::fs::write(dir.join("m.txt"), "mine\n").unwrap();
        run_on(&mut app, "commit main work", ContextMenuAction::ReflogPutBack);
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(head(&dir), before);
        assert!(status(&app).starts_with("Not moved, nothing changed"), "{}", status(&app));
        assert_eq!(std::fs::read_to_string(dir.join("m.txt")).unwrap(), "mine\n");
        cleanup(&dir);
    }

    #[test]
    fn an_entry_is_picked_switched_to_copied_and_shown_in_the_list() {
        let (mut app, dir) = app("reflog-actions");
        let lost = view(&app).all[4].hash.clone();
        app.reflog.as_mut().unwrap().select_row(4);
        press(&mut app, KeyCode::Char('c'));
        let Mode::Confirm(ConfirmAction::RefOp { lines, .. }, _) = app.mode().clone() else {
            panic!("no question: {}", status(&app));
        };
        assert_eq!(lines[0], "Cherry-pick into main?");
        press(&mut app, KeyCode::Char('y'));
        // The pick runs beside the UI.
        for _ in 0..1000 {
            app.maybe_finish_net_job();
            if app.net_job.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(dir.join("g.txt").exists(), "{}", status(&app));
        assert!(rows(&app)[0].starts_with("cherry-pick"), "the view follows: {:?}", rows(&app));

        // Not in the commit list: said, the view stays.
        app.run_reflog_menu_action(ContextMenuAction::ReflogShowInList);
        assert!(matches!(app.mode(), Mode::Reflog));
        assert!(status(&app).contains("is not in the commit list"), "{}", status(&app));

        // A switch to a commit asks about the detached HEAD first.
        run_on(&mut app, "commit gone work", ContextMenuAction::ReflogSwitch);
        assert!(matches!(app.mode(), Mode::Confirm(..) | Mode::RefChoice), "{}", status(&app));
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(head(&dir), lost, "{}", status(&app));
        assert_eq!(git::current_branch(&dir), None);
        cleanup(&dir);
    }
}

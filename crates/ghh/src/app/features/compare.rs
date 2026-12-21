//! Two commits, branches or tags compared, or one with the files on disk.
//!
//! They are chosen in the menus of the commit list, the branches and the
//! tags: "Mark to compare" on the first, "Compare with the marked one" on
//! the second, or in one step with the branch one is on. The view
//! (`Mode::Compare`) lies over the one it was opened from, and stays
//! there until Esc, like a merge view: in another view it waits in
//! `App::compare_kept`. Its panes are those of the branches view
//! (`RefsState`): the commits only one side has, the files, the changes.

use crate::app::App;
use crate::app::features::diff_files::DiffFiles;
use crate::app::features::refs::{PREVIEW_COMMITS, RefsFocus, RefsState};
use crate::app::models::{ContextMenuAction, Mode};
use crate::git::{self, CompareFact, Comparison};
use crate::ui::helpers::fit_path;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::path::Path;
use std::sync::mpsc::TryRecvError;

/// One side of a comparison, and what is marked for one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompareSide {
    /// What it is called on screen: `main`, `f94d1ff`.
    pub label: String,
    /// Full name of the branch or tag, full hash of the commit. `None`:
    /// the files on disk.
    pub rev: Option<String>,
    /// A branch or a tag, not a commit.
    pub is_ref: bool,
}

impl CompareSide {
    fn disk() -> Self {
        Self { label: "files on disk".into(), rev: None, is_ref: false }
    }
}

/// What is known of the two sides; each part comes when git has it.
#[derive(Default)]
pub struct Facts {
    /// Hash, subject and author of `from` and of `to`.
    pub sides: (Option<String>, Option<String>),
    /// Commits only `from` has, and only `to` has.
    pub counts: Option<(usize, usize)>,
    /// Where the two parted; `Some(None)`: they have no common commit.
    pub parted: Option<Option<String>>,
    /// Files that differ, lines added, lines removed.
    pub size: Option<(usize, usize, usize)>,
}

/// The changes of the whole comparison while only one commit is shown:
/// between releases git needs seconds to print them again.
struct Kept {
    lines: Vec<String>,
    files: DiffFiles,
    scroll: usize,
}

/// The open Compare view.
pub struct CompareView {
    /// The side the changes start from.
    pub from: CompareSide,
    pub to: CompareSide,
    /// The two as they were when the view was opened or read again (`r`).
    pub comparison: Comparison,
    /// The panes. Two entries: the commits only `to` has, then those only
    /// `from` has.
    pub side: RefsState,
    pub facts: Facts,
    facts_rx: Option<git::Reading<CompareFact>>,
    kept: Option<Kept>,
    /// The cursor and the scroll position in the commits of the side that
    /// is not shown, and the filter they were left with.
    other_cursor: (usize, usize, String),
}

impl CompareView {
    /// Resolve the two sides; the error says which one is gone.
    fn open(repo_path: &Path, from: CompareSide, to: CompareSide, since_parted: bool) -> Result<Self, String> {
        let hash_of = |side: &CompareSide| match &side.rev {
            Some(rev) => (git::ref_hash(repo_path, rev).map(Some))
                .ok_or_else(|| format!("{} does not exist any more.", side.label)),
            None => Ok(None),
        };
        let comparison = Comparison {
            from: hash_of(&from)?.ok_or("The files on disk can only be the second side.")?,
            to: hash_of(&to)?,
            since_parted,
        };
        let mut side = RefsState::of_revisions(
            &[(&to.label, &comparison.range_of_to()), (&from.label, &comparison.range_of_from())],
            PREVIEW_COMMITS,
        );
        side.side.focus = RefsFocus::Commits;
        side.side.whole = Some(comparison.clone());
        Ok(Self {
            facts_rx: Some(comparison.read_facts(repo_path)),
            from,
            to,
            comparison,
            side,
            facts: Facts::default(),
            kept: None,
            other_cursor: Default::default(),
        })
    }

    /// Once per main loop turn.
    fn poll(&mut self, repo_path: &Path) {
        while let Some(reading) = &self.facts_rx {
            match reading.try_recv() {
                Ok(CompareFact::Sides { from, to }) => self.facts.sides = (from, to),
                Ok(CompareFact::Counts { only_from, only_to }) => self.facts.counts = Some((only_from, only_to)),
                Ok(CompareFact::Parted(at)) => self.facts.parted = Some(at),
                Ok(CompareFact::Size { files, added, removed }) => self.facts.size = Some((files, added, removed)),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => self.facts_rx = None,
            }
        }
        self.side.poll(repo_path, false);
    }

    /// git still works on what the details say.
    pub fn facts_reading(&self) -> bool {
        self.facts_rx.is_some()
    }

    /// The commits shown are those only `to` has.
    pub fn shows_to(&self) -> bool {
        self.side.list_state.selected() != Some(1)
    }

    /// `→`, `←`, and a click on its name: the commits of the other side,
    /// with the cursor where it was there.
    pub(crate) fn show_other_side(&mut self) {
        let here = (self.side.side.selected, self.side.preview_scroll, self.side.side.commit_filter.clone());
        let (selected, scroll, filter) = std::mem::replace(&mut self.other_cursor, here);
        self.side.select_by(if self.shows_to() { 1 } else { -1 });
        self.side.side.focus = RefsFocus::Commits;
        // Under another filter it would be on another commit.
        if filter == self.side.side.commit_filter {
            self.side.side.selected = selected;
            self.side.preview_scroll = scroll;
        }
    }

    /// The changes are those of the commit under the cursor only.
    pub fn only_commit(&self) -> bool {
        self.side.side.whole.is_none()
    }

    /// Enter: the changes of the commit under the cursor only.
    fn show_commit(&mut self) {
        if self.side.preview.is_empty() {
            return;
        }
        let shown = self.side.changes_shown();
        let side = &mut self.side.side;
        side.whole = None;
        // A whole comparison still being read ends here.
        side.changes_rx = None;
        if shown {
            self.kept = Some(Kept {
                lines: std::mem::take(&mut side.changes),
                files: std::mem::take(&mut side.files),
                scroll: side.changes_scroll,
            });
            side.changes_for = None;
        }
    }

    /// Back to the changes of the whole comparison, as they were left.
    fn show_whole(&mut self) {
        let side = &mut self.side.side;
        side.whole = Some(self.comparison.clone());
        side.changes_rx = None;
        if let Some(kept) = self.kept.take() {
            side.changes = kept.lines;
            side.files = kept.files;
            side.changes_scroll = kept.scroll;
            side.changes_for = Some(self.comparison.key());
        }
    }

    /// The names of the two sides with their counts, for the title of the
    /// commits pane `width` wide: the one shown in brackets.
    pub(crate) fn title_names(&self, width: u16) -> [(String, bool); 2] {
        let count = |count: Option<usize>| count.map_or("\u{2026}".to_string(), |count| count.to_string());
        let (only_from, only_to) = (self.facts.counts.map(|counts| counts.0), self.facts.counts.map(|counts| counts.1));
        let (to_count, from_count) = (count(only_to), count(only_from));
        // Corners, blanks, brackets and the counts come off the width.
        let counts = to_count.chars().count() + from_count.chars().count();
        let room = usize::from(width).saturating_sub(10 + counts);
        let (to_long, from_long) = (self.to.label.chars().count(), self.from.label.chars().count());
        // A short name leaves its room to the other one.
        let half = room / 2;
        let (to_room, from_room) = match (to_long <= half, from_long <= half) {
            _ if to_long + from_long <= room => (to_long, from_long),
            (true, _) => (to_long, room - to_long),
            (_, true) => (room - from_long, from_long),
            _ => (half, half),
        };
        let text = |label: &str, room: usize, count: &str, shown: bool| {
            let text = format!("{} {count}", fit_path(label, room));
            (if shown { format!("[{text}]") } else { text }, shown)
        };
        [
            text(&self.to.label, to_room, &to_count, self.shows_to()),
            text(&self.from.label, from_room, &from_count, !self.shows_to()),
        ]
    }

    /// Column `column` of the title row, counted from the left border, is
    /// on the name of the side that is not shown.
    pub(crate) fn other_side_at(&self, width: u16, column: u16) -> bool {
        let mut at = 2;
        for (text, shown) in self.title_names(width) {
            let end = at + text.chars().count() as u16;
            if (at..end).contains(&column) {
                return !shown;
            }
            at = end + 2;
        }
        false
    }

    /// `main → topic, since they parted`.
    pub fn in_words(&self) -> String {
        let how = match (&self.to.rev, self.comparison.since_parted) {
            (None, false) => "with the uncommitted changes, not the untracked".to_string(),
            (_, true) => format!("only what {} did since they parted", self.to.label),
            (_, false) => "all that differs, as they are now".to_string(),
        };
        format!("{} \u{2192} {}: {how}", self.from.label, self.to.label)
    }

    /// Why the commits pane is empty, once that is known.
    pub fn no_commits(&self) -> Option<String> {
        if self.side.preview_reading() || self.side.preview_for.is_none() || !self.side.preview.is_empty() {
            return None;
        }
        if !self.side.side.commit_filter.is_empty() {
            return Some("No commit matches. Esc clears the filter.".into());
        }
        let (shown, other) = if self.shows_to() { (&self.to, &self.from) } else { (&self.from, &self.to) };
        Some(match self.comparison.same_commit() {
            true => format!(
                "{} and {} are the same commit, {}.",
                self.from.label,
                self.to.label,
                &self.comparison.from[..7]
            ),
            false => format!("{} has every commit of {}.", other.label, shown.label),
        })
    }

    /// Key hints while the commits have the keys.
    pub(crate) fn hints(&self) -> Vec<String> {
        [
            ("h/?: help", true),
            ("Enter: only this commit", !self.only_commit()),
            ("←/→: sides", true),
            ("Esc: the whole comparison", self.only_commit()),
            ("Esc: back", !self.only_commit()),
            ("I: swap sides", self.to.rev.is_some()),
            (".: menu", true),
            ("Tab: next pane", true),
            ("/: filter commits", true),
            ("y: copy hash", true),
            ("r: read again", true),
            ("q: quit", true),
        ]
        .into_iter()
        .filter(|(_, shown)| *shown)
        .map(|(hint, _)| hint.to_string())
        .collect()
    }
}

// ── App impl: choosing ────────────────

impl App {
    /// What the menu and `|` are about: the commit under the cursor of
    /// the commit list or of a commits pane, the branch or the tag.
    pub(crate) fn compare_target(&self) -> Option<CompareSide> {
        let commit = |short: &str, hash: &str| CompareSide {
            label: short.to_string(),
            rev: Some(hash.to_string()),
            is_ref: false,
        };
        match self.mode() {
            Mode::Normal => self.selected_commit().map(|it| commit(it.short_hash(), &it.hash)),
            Mode::Refs => {
                let refs = self.refs.as_ref()?;
                // The files and the changes are those of that commit.
                if refs.side.focus != RefsFocus::List {
                    return self.pane_commit().map(|it| commit(&it.short_hash, &it.hash));
                }
                refs.selected().map(|entry| CompareSide {
                    label: entry.name.clone(),
                    rev: Some(entry.full_name.clone()),
                    is_ref: true,
                })
            }
            _ => None,
        }
    }

    /// Is the commit, branch or tag under the cursor the marked one?
    /// `None`: nothing is marked, or the view has nothing to compare. By
    /// the full name: the short hash can differ from pane to pane.
    pub(crate) fn on_compare_mark(&self) -> Option<bool> {
        Some(self.compare_mark.as_ref()?.rev == self.compare_target()?.rev)
    }

    /// The entries of the "compare" section of those menus. While
    /// something is marked they are the whole menu.
    pub(crate) fn compare_actions(&self) -> Vec<ContextMenuAction> {
        use ContextMenuAction as Entry;
        let Some(target) = self.compare_target() else {
            return Vec::new();
        };
        let on_mark = self.on_compare_mark();
        if on_mark == Some(false) {
            return vec![Entry::CompareWithMarked, Entry::CompareMarkInstead, Entry::CompareForgetMark];
        }
        let mut actions = Vec::new();
        if on_mark == Some(true) {
            actions.push(Entry::CompareUnmark);
        }
        let is_head = || (self.refs.as_ref().and_then(|refs| refs.selected())).is_some_and(|entry| entry.is_head);
        if target.is_ref && !is_head() {
            actions.push(Entry::CompareWithCurrent);
        }
        actions.push(Entry::CompareWithDisk);
        if on_mark.is_none() {
            actions.push(Entry::CompareMark);
        }
        actions
    }

    /// `|`: mark this one; on the marked one drop the mark; on another
    /// compare the two.
    pub(crate) fn compare_key(&mut self) {
        if self.compare_target().is_none() {
            self.status_message = Some("Nothing selected to compare.".into());
            return;
        }
        self.run_compare_action(match self.on_compare_mark() {
            None => ContextMenuAction::CompareMark,
            Some(true) => ContextMenuAction::CompareUnmark,
            Some(false) => ContextMenuAction::CompareWithMarked,
        });
    }

    /// What `|` does now, for the key hints and the status line.
    pub(crate) fn compare_key_hint(&self) -> &'static str {
        match (self.on_compare_mark(), &self.compare_mark) {
            (Some(true), _) => "|: unmark",
            (Some(false), _) => "|: compare with this one",
            (None, Some(_)) => "|: compare, on a commit, branch or tag",
            (None, None) => "|: mark to compare",
        }
    }

    /// The same section in the menu of the Compare view itself.
    pub(crate) fn compare_view_actions(&self) -> Vec<ContextMenuAction> {
        use ContextMenuAction as Entry;
        let Some(view) = &self.compare else {
            return Vec::new();
        };
        let section = "compare";
        let mut actions = vec![
            match view.only_commit() {
                true => Entry::key("Changes of the whole comparison  Enter", KeyCode::Enter, section),
                false => Entry::key("Changes of this commit only  Enter", KeyCode::Enter, section),
            },
            Entry::key("Commits of the other side  ←/→", KeyCode::Right, section),
        ];
        if view.to.rev.is_some() {
            actions.push(Entry::key("Swap the sides  I", KeyCode::Char('I'), section));
        }
        actions.push(match view.comparison.since_parted {
            true => Entry::CompareAsTheyAre,
            false => Entry::CompareSinceParted,
        });
        actions.push(Entry::key("Read again  r", KeyCode::Char('r'), section));
        actions
    }

    /// Run an entry of either section.
    pub(crate) fn run_compare_action(&mut self, action: ContextMenuAction) {
        match action {
            ContextMenuAction::CompareUnmark | ContextMenuAction::CompareForgetMark => {
                return self.forget_compare_mark();
            }
            ContextMenuAction::CompareSinceParted | ContextMenuAction::CompareAsTheyAre => {
                let since_parted = action == ContextMenuAction::CompareSinceParted;
                if let Some((from, to)) = self.compare.as_ref().map(|view| (view.from.clone(), view.to.clone())) {
                    self.read_comparison(from, to, since_parted);
                }
                return;
            }
            _ => {}
        }
        let Some(target) = self.compare_target() else {
            return;
        };
        match action {
            ContextMenuAction::CompareMark | ContextMenuAction::CompareMarkInstead => {
                self.status_message = None;
                self.compare_mark = Some(target);
            }
            ContextMenuAction::CompareWithMarked => {
                let Some(mark) = self.compare_mark.clone() else {
                    return;
                };
                // A branch: what it did since it left the other. Two
                // commits: the two as they are, the older one first.
                let since_parted = mark.is_ref || target.is_ref;
                let place = |side: &CompareSide| self.commit_position(side.rev.as_deref()?);
                let newer_first = !since_parted
                    && place(&mark).zip(place(&target)).is_some_and(|(mark, target)| mark < target);
                let (from, to) = if newer_first { (target, mark) } else { (mark, target) };
                if self.enter_compare(from, to, since_parted) {
                    self.compare_mark = None;
                }
            }
            ContextMenuAction::CompareWithCurrent => {
                let current = match git::current_branch(&self.repo_path) {
                    Some(branch) => {
                        CompareSide { rev: Some(format!("refs/heads/{branch}")), label: branch, is_ref: true }
                    }
                    None => CompareSide { label: "HEAD".into(), rev: Some("HEAD".into()), is_ref: true },
                };
                self.enter_compare(current, target, true);
            }
            ContextMenuAction::CompareWithDisk => {
                self.enter_compare(target, CompareSide::disk(), false);
            }
            _ => {}
        }
    }

    /// "Unmark", `|` on the marked one, and Esc in the commit list.
    pub(crate) fn forget_compare_mark(&mut self) {
        if let Some(mark) = self.compare_mark.take() {
            self.say_about_row(format!("{} is not marked any more.", mark.label));
        }
    }

    // ── App impl: the view ────────────────

    /// Open the view over the one on screen; false: a side is gone, which
    /// the status line says.
    fn enter_compare(&mut self, from: CompareSide, to: CompareSide, since_parted: bool) -> bool {
        self.clear_text_selection();
        self.status_message = None;
        if !self.read_comparison(from, to, since_parted) {
            return false;
        }
        // One at a time: the new one is in place of one left elsewhere.
        self.compare_kept = None;
        self.hints_page = 0;
        self.nav.push(Mode::Compare);
        true
    }

    /// Put a comparison into the view, in place of the one there.
    fn read_comparison(&mut self, from: CompareSide, to: CompareSide, since_parted: bool) -> bool {
        match CompareView::open(&self.repo_path, from, to, since_parted) {
            Ok(view) => {
                // git behind the old one is ended with it.
                self.compare = Some(view);
                true
            }
            Err(error) => {
                self.status_message = Some(error);
                false
            }
        }
    }

    /// Leave the view for the one under it, when it is open.
    pub(crate) fn close_compare(&mut self) {
        if matches!(self.mode(), Mode::Compare) {
            self.nav.pop();
            self.compare = None;
            self.status_message = None;
            self.hints_page = 0;
            self.clear_text_selection();
        }
    }

    /// Another view is gone to: the comparison waits for the one it lies
    /// over.
    pub(crate) fn keep_compare(&mut self) {
        let over = self.base_view();
        if matches!(self.mode(), Mode::Compare) {
            self.nav.pop();
            self.compare_kept = self.compare.take().map(|view| (over, view));
        }
    }

    /// The view on screen is the one a kept comparison lies over: show it.
    pub(crate) fn resume_compare(&mut self) {
        let here = self.current_view();
        if let Some((_, view)) = self.compare_kept.take_if(|(over, _)| Some(*over) == here) {
            self.compare = Some(view);
            self.nav.push(Mode::Compare);
            self.status_message = None;
            self.hints_page = 0;
            self.clear_text_selection();
        }
    }

    pub(crate) fn maybe_poll_compare(&mut self) {
        // Also one that waits: git behind it goes on.
        if let Some(view) = self.compare.as_mut().or(self.compare_kept.as_mut().map(|(_, view)| view)) {
            view.poll(&self.repo_path);
        }
    }

    /// The filter of its commits is being typed: letters are text.
    pub(crate) fn compare_typing(&self) -> bool {
        matches!(self.mode(), Mode::Compare)
            && self.compare.as_ref().is_some_and(|view| view.side.side.commit_filter_input)
    }

    /// Keys of the Compare view (`help.rs` describes them). `true`: quit.
    pub(crate) fn handle_compare(&mut self, key: KeyEvent) -> bool {
        let Some(view) = self.compare.as_mut() else {
            self.nav.reset(Mode::Normal);
            return false;
        };
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return true;
        }
        if view.side.side.commit_filter_input {
            view.side.type_commit_filter(key);
            return false;
        }
        // The arrows stay in here, between the two sides.
        if matches!(key.code, KeyCode::Left | KeyCode::Right) {
            view.show_other_side();
            return false;
        }
        // The keys every view shares (digits, U, f, F).
        if self.handle_view_key(key) {
            return false;
        }
        let (Some((commits, ..)), Some((files, patch))) = (self.compare_regions(), self.files_patch_regions()) else {
            return false;
        };
        let Some(view) = self.compare.as_mut() else {
            return false;
        };
        let focus = view.side.side.focus;
        let pane = match focus {
            RefsFocus::Files => files,
            RefsFocus::Changes => patch,
            RefsFocus::List | RefsFocus::Commits => commits,
        };
        let page = crate::app::layout::pane_page_step(pane) as isize;
        let step = |view: &mut CompareView, delta: isize| match focus {
            RefsFocus::Files => view.side.move_file_by(delta),
            RefsFocus::Changes => view.side.scroll_changes(delta),
            RefsFocus::List | RefsFocus::Commits => view.side.select_commit_by(delta),
        };
        match key.code {
            KeyCode::Char('q') => return true,
            // One step at a time: to the commits, their filter off, the
            // whole comparison again, then out.
            KeyCode::Esc | KeyCode::Backspace => {
                if focus != RefsFocus::Commits {
                    view.side.side.focus = RefsFocus::Commits;
                } else if !view.side.side.commit_filter.is_empty() {
                    view.side.side.commit_filter.clear();
                    view.side.side.selected = 0;
                } else if view.only_commit() {
                    view.show_whole();
                } else {
                    self.close_compare();
                }
            }
            KeyCode::Enter if focus == RefsFocus::Commits => match view.only_commit() {
                true => view.show_whole(),
                false => view.show_commit(),
            },
            KeyCode::Char('I') if view.to.rev.is_none() => {
                self.status_message = Some("The uncommitted changes stay the second side.".into());
            }
            KeyCode::Char('I') => {
                let (from, to, since) = (view.to.clone(), view.from.clone(), view.comparison.since_parted);
                self.read_comparison(from, to, since);
            }
            KeyCode::Char('r') => {
                let (from, to, since) = (view.from.clone(), view.to.clone(), view.comparison.since_parted);
                if self.read_comparison(from, to, since) {
                    self.status_message = Some("Compared again.".into());
                }
            }
            KeyCode::Char('y') => {
                if let Some(hash) = self.pane_commit().map(|commit| commit.hash.clone()) {
                    let copied = self.write_clipboard_text(&hash);
                    self.status_message =
                        Some(if copied { format!("Copied: {hash}") } else { "Clipboard unavailable.".into() });
                }
            }
            KeyCode::Tab | KeyCode::BackTab => {
                let order = [RefsFocus::Commits, RefsFocus::Files, RefsFocus::Changes];
                let at = order.iter().position(|pane| *pane == focus).unwrap_or(0);
                // Among three panes, two forward is one back (BackTab).
                let to = if key.code == KeyCode::Tab { at + 1 } else { at + 2 };
                view.side.side.focus = order[to % 3];
            }
            KeyCode::Down | KeyCode::Char('j') => step(view, 1),
            KeyCode::Up | KeyCode::Char('k') => step(view, -1),
            KeyCode::PageDown | KeyCode::Char('p') => step(view, page),
            KeyCode::PageUp | KeyCode::Char('P') => step(view, -page),
            KeyCode::Home | KeyCode::Char('g') => step(view, isize::MIN),
            KeyCode::End | KeyCode::Char('G') => step(view, isize::MAX),
            // The files and the diff take `/` before this.
            KeyCode::Char('/') => self.open_commit_filter(),
            KeyCode::Char('.') => {
                let (x, y) = (commits.x.saturating_add(1), commits.y.saturating_add(1));
                match self.pane_commit() {
                    Some(_) => self.open_pane_commit_menu(x, y),
                    // No commit on this side: what is left to do.
                    None => {
                        let actions = self.compare_view_actions().into_iter().skip(1).collect();
                        self.open_context_menu(x, y, actions);
                    }
                }
            }
            _ => {}
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::refs::testing::{commit, repo, run};
    use ratatui::layout::Rect;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    /// `main` is checked out: "main two" only there, "topic one" and
    /// "topic two" only on `topic`; they parted at "root".
    fn app(name: &str) -> (App, PathBuf) {
        let dir = repo(name);
        let mut app = App::new(dir.clone(), true);
        let until = Instant::now() + Duration::from_secs(10);
        while app.history_loading || app.commits.is_empty() {
            assert!(Instant::now() < until, "the history is not read");
            app.maybe_finish_history_load();
            std::thread::sleep(Duration::from_millis(5));
        }
        (app, dir)
    }

    fn clean(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    fn press(app: &mut App, code: KeyCode) {
        app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    /// Wait until the panes and the details say what they will.
    fn settle(app: &mut App) {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            app.maybe_finish_history_load();
            let view = app.compare.as_ref().unwrap();
            let commits = view.side.selected().map(|entry| &entry.full_name) == view.side.preview_for.as_ref();
            if commits && !view.facts_reading() && (view.side.changes_shown() || view.side.wanted_changes().is_none()) {
                return;
            }
            assert!(Instant::now() < until, "not read");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn view(app: &App) -> &CompareView {
        app.compare.as_ref().unwrap()
    }

    fn subjects(app: &App) -> Vec<&str> {
        view(app).side.preview.iter().map(|commit| commit.subject.as_str()).collect()
    }

    fn files(app: &App) -> Vec<&str> {
        view(app).side.side.files.files.iter().map(|file| file.path.as_str()).collect()
    }

    /// Give the keys to the commits pane, once it has its commits.
    fn to_commits(app: &mut App) {
        let until = Instant::now() + Duration::from_secs(10);
        let read = |refs: &RefsState| refs.preview_for.as_ref() == refs.selected().map(|entry| &entry.full_name);
        while !read(app.refs.as_ref().unwrap()) {
            assert!(Instant::now() < until, "not read");
            app.maybe_poll_refs();
            std::thread::sleep(Duration::from_millis(5));
        }
        app.refs.as_mut().unwrap().side.focus = RefsFocus::Commits;
    }

    /// Branches with the cursor on `name`.
    fn on_branch(app: &mut App, name: &str) {
        app.switch_view_to(2);
        app.refs.as_mut().unwrap().select_named(Some(&format!("refs/heads/{name}")));
    }

    fn titles(app: &App) -> Vec<String> {
        view(app).title_names(80).into_iter().map(|(text, _)| text).collect()
    }

    #[test]
    fn a_branch_against_the_one_checked_out_shows_what_it_did_since_they_parted() {
        let (mut app, dir) = app("cmp-current");
        on_branch(&mut app, "main");
        assert!(!app.compare_actions().contains(&ContextMenuAction::CompareWithCurrent), "with itself");
        on_branch(&mut app, "topic");
        assert!(app.compare_actions().contains(&ContextMenuAction::CompareWithCurrent));
        app.run_compare_action(ContextMenuAction::CompareWithCurrent);
        settle(&mut app);
        assert_eq!(subjects(&app), ["topic two", "topic one"]);
        assert_eq!(files(&app), ["t.txt"]);
        assert_eq!(titles(&app), ["[topic 2]", "main 1"]);
        assert!(view(&app).in_words().starts_with("main \u{2192} topic: only what topic did"));

        // The other side: its commits; the changes stay the comparison's.
        press(&mut app, KeyCode::Right);
        settle(&mut app);
        assert_eq!(subjects(&app), ["main two"]);
        assert_eq!(titles(&app), ["topic 2", "[main 1]"]);
        assert_eq!(files(&app), ["t.txt"]);

        // As they are now: what only main has is missing in topic.
        app.run_compare_action(ContextMenuAction::CompareAsTheyAre);
        settle(&mut app);
        assert_eq!(files(&app), ["b.txt", "t.txt"]);

        // Out, to the view it was opened from.
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Refs) && app.compare.is_none());
        clean(&dir);
    }

    #[test]
    fn swapped_sides_show_what_the_other_one_did() {
        let (mut app, dir) = app("cmp-swap");
        on_branch(&mut app, "topic");
        app.run_compare_action(ContextMenuAction::CompareWithCurrent);
        press(&mut app, KeyCode::Char('I'));
        settle(&mut app);
        assert_eq!((view(&app).from.label.as_str(), view(&app).to.label.as_str()), ("topic", "main"));
        assert_eq!(subjects(&app), ["main two"]);
        assert_eq!(files(&app), ["b.txt"]);
        clean(&dir);
    }

    /// Enter narrows the changes to a commit, and then follows the cursor;
    /// Esc brings back the whole, with the file picked there, without
    /// reading it again.
    #[test]
    fn enter_shows_one_commit_and_esc_the_whole_again() {
        let (mut app, dir) = app("cmp-enter");
        on_branch(&mut app, "topic");
        app.run_compare_action(ContextMenuAction::CompareWithCurrent);
        // Two files: one alone cannot be picked.
        app.run_compare_action(ContextMenuAction::CompareAsTheyAre);
        settle(&mut app);
        let whole = view(&app).side.side.changes.clone();
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(view(&app).side.side.files.only(), Some(0));
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Enter);
        settle(&mut app);
        let of = |app: &App| view(app).side.side.changes[0].clone();
        let newest = view(&app).side.preview[0].short_hash.clone();
        assert!(of(&app).contains(&newest), "{}", of(&app));
        press(&mut app, KeyCode::Char('j'));
        settle(&mut app);
        let older = view(&app).side.preview[1].short_hash.clone();
        assert!(of(&app).contains(&older), "{}", of(&app));

        press(&mut app, KeyCode::Esc);
        assert!(view(&app).side.changes_shown(), "kept, not read again");
        assert_eq!(view(&app).side.side.changes, whole);
        assert_eq!(view(&app).side.side.files.only(), Some(0));
        press(&mut app, KeyCode::Esc);
        assert!(app.compare.is_none());
        clean(&dir);
    }

    /// Two commits: the older one is the start, whichever was marked.
    #[test]
    fn two_commits_are_compared_from_the_older_to_the_newer() {
        let (mut app, dir) = app("cmp-commits");
        let at = |app: &App, subject: &str| app.commits.iter().position(|it| it.message == subject).unwrap();
        for (first, second) in [("root", "main two"), ("main two", "root")] {
            let (mark, target) = (at(&app, first), at(&app, second));
            app.select_commit_idx(mark);
            app.run_compare_action(ContextMenuAction::CompareMark);
            assert!(!app.compare_actions().contains(&ContextMenuAction::CompareWithMarked), "with itself");
            app.select_commit_idx(target);
            app.run_compare_action(ContextMenuAction::CompareWithMarked);
            settle(&mut app);
            assert_eq!(view(&app).from.rev.as_deref(), Some(app.commits[at(&app, "root")].hash.as_str()));
            assert!(!view(&app).comparison.since_parted);
            assert_eq!(files(&app), ["b.txt"]);
            assert!(app.compare_mark.is_none(), "used");
            press(&mut app, KeyCode::Esc);
        }
        clean(&dir);
    }

    /// The mark goes with the user from view to view. Esc drops it where
    /// Esc leaves nothing else: in the commit list.
    #[test]
    fn a_mark_is_kept_over_the_views_until_it_is_used_or_dropped() {
        let (mut app, dir) = app("cmp-mark");
        on_branch(&mut app, "topic");
        app.run_compare_action(ContextMenuAction::CompareMark);
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Normal));
        assert_eq!(app.compare_mark.as_ref().map(|mark| mark.label.as_str()), Some("topic"));
        assert!(app.compare_actions().contains(&ContextMenuAction::CompareWithMarked));
        press(&mut app, KeyCode::Esc);
        assert!(app.compare_mark.is_none());
        assert_eq!(app.status_message.as_deref(), Some("topic is not marked any more."));
        clean(&dir);
    }

    /// The labels of the menu `.` opens.
    fn menu(app: &mut App) -> Vec<&'static str> {
        app.context_menu = None;
        press(app, KeyCode::Char('.'));
        app.context_menu.take().unwrap().actions.iter().map(|action| action.label(true)).collect()
    }

    /// Something is marked: the menus have what is about the mark, and no
    /// other entry.
    #[test]
    fn the_menu_is_only_about_the_mark_while_there_is_one() {
        let (mut app, dir) = app("cmp-menu");
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 150, 36))));
        let on_another = ["Compare with the marked one  |", "Mark this one instead", "Unmark"];
        let full = menu(&mut app);
        assert!(full.contains(&"Mark to compare  |") && full.len() > 10, "{full:?}");
        app.select_commit_idx(0);
        press(&mut app, KeyCode::Char('|'));
        assert_eq!(menu(&mut app), ["Unmark  |", "Compare with the uncommitted changes"]);
        app.select_commit_idx(1);
        assert_eq!(menu(&mut app), on_another);

        // Branches: the list, and the commits pane.
        on_branch(&mut app, "topic");
        assert_eq!(menu(&mut app), on_another);
        app.run_compare_action(ContextMenuAction::CompareMarkInstead);
        assert_eq!(app.compare_mark.as_ref().map(|mark| mark.label.as_str()), Some("topic"));
        let on_it = ["Unmark  |", "Compare with the branch you are on", "Compare with the uncommitted changes"];
        assert_eq!(menu(&mut app), on_it);
        on_branch(&mut app, "main");
        press(&mut app, KeyCode::Char('|'));
        assert!(app.compare.is_some() && app.compare_mark.is_none(), "compared");
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char('|'));
        assert_eq!(menu(&mut app), ["Unmark  |", "Compare with the uncommitted changes"], "the branch you are on");
        to_commits(&mut app);
        assert_eq!(menu(&mut app), on_another);

        // Unmarked: the whole menu again.
        app.forget_compare_mark();
        assert!(menu(&mut app).contains(&"Mark to compare  |"));
        clean(&dir);
    }

    /// `|` marks, unmarks on the marked one, and compares on another.
    #[test]
    fn the_key_marks_unmarks_and_compares() {
        let (mut app, dir) = app("cmp-key");
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 150, 36))));
        let bar = KeyCode::Char('|');
        app.select_commit_idx(0);
        let newest = app.commits[0].hash.clone();
        press(&mut app, bar);
        assert_eq!(app.compare_mark.as_ref().and_then(|mark| mark.rev.clone()), Some(newest.clone()));
        press(&mut app, bar);
        assert!(app.compare_mark.is_none() && app.compare.is_none());

        // The same commit in a commits pane is the marked one too.
        press(&mut app, bar);
        on_branch(&mut app, "main");
        to_commits(&mut app);
        assert_eq!(app.pane_commit().unwrap().hash, newest);
        press(&mut app, bar);
        assert!(app.compare_mark.is_none() && app.compare.is_none(), "unmarked");
        press(&mut app, bar);
        press(&mut app, KeyCode::Down);
        press(&mut app, bar);
        settle(&mut app);
        assert_eq!(view(&app).to.rev.as_deref(), Some(newest.as_str()));
        press(&mut app, KeyCode::Esc);

        // A branch, then a commit of the list. The keys are still with the
        // commits pane: back to the branches first.
        app.refs.as_mut().unwrap().side.focus = RefsFocus::List;
        on_branch(&mut app, "topic");
        press(&mut app, bar);
        app.switch_view_to(1);
        app.select_commit_idx(0);
        press(&mut app, bar);
        settle(&mut app);
        assert_eq!(view(&app).from.label, "topic");
        clean(&dir);
    }

    /// What is said about one row is gone with the next row or view, and
    /// does not come back; a popup in between does not take it away.
    #[test]
    fn what_is_said_about_a_row_goes_when_the_row_is_left() {
        let (mut app, dir) = app("cmp-said");
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 150, 36))));
        let bar = KeyCode::Char('|');
        let said = |app: &App| app.status_message.clone().unwrap_or_default();
        on_branch(&mut app, "topic");
        for (keys, text) in [(vec![bar, bar], "topic is not marked any more."), (vec![KeyCode::Char(' ')], "Pinned topic. Space: unpin")] {
            for code in &keys {
                press(&mut app, *code);
            }
            assert_eq!(said(&app), text);
            press(&mut app, KeyCode::Char('h'));
            press(&mut app, KeyCode::Esc);
            assert_eq!(said(&app), text, "a popup over the same row");
            press(&mut app, KeyCode::Up);
            assert_eq!(said(&app), "", "another row");
            press(&mut app, KeyCode::Down);
            assert_eq!(said(&app), "", "back on the row");
        }
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(said(&app), "Unpinned topic.");
        press(&mut app, KeyCode::Char('1'));
        assert!(!said(&app).contains("npinned"), "another view: {}", said(&app));
        press(&mut app, KeyCode::Char('2'));
        assert!(!said(&app).contains("npinned"), "and back: {}", said(&app));

        // In the commit list too, and other messages stay.
        press(&mut app, KeyCode::Char('1'));
        app.select_commit_idx(0);
        press(&mut app, bar);
        press(&mut app, bar);
        assert!(said(&app).ends_with("is not marked any more."), "{}", said(&app));
        press(&mut app, KeyCode::Down);
        assert_eq!(said(&app), "");
        app.status_message = Some("Commit deleted. U: undo".into());
        press(&mut app, KeyCode::Down);
        assert_eq!(said(&app), "Commit deleted. U: undo");
        clean(&dir);
    }

    #[test]
    fn a_marked_branch_that_is_gone_is_named() {
        let (mut app, dir) = app("cmp-gone");
        on_branch(&mut app, "topic");
        app.run_compare_action(ContextMenuAction::CompareMark);
        run(&dir, &["branch", "-D", "topic"]);
        on_branch(&mut app, "main");
        app.run_compare_action(ContextMenuAction::CompareWithMarked);
        assert!(app.compare.is_none() && matches!(app.mode(), Mode::Refs));
        assert_eq!(app.status_message.as_deref(), Some("topic does not exist any more."));
        clean(&dir);
    }

    #[test]
    fn a_commit_is_compared_with_the_uncommitted_changes() {
        let (mut app, dir) = app("cmp-disk");
        std::fs::write(dir.join("a.txt"), "edited\n").unwrap();
        let root = app.commits.iter().position(|it| it.message == "root").unwrap();
        app.select_commit_idx(root);
        app.run_compare_action(ContextMenuAction::CompareWithDisk);
        settle(&mut app);
        assert_eq!(files(&app), ["a.txt", "b.txt"]);
        assert_eq!(subjects(&app), ["main two"]);
        press(&mut app, KeyCode::Char('I'));
        assert_eq!(app.status_message.as_deref(), Some("The uncommitted changes stay the second side."));
        assert_eq!(view(&app).to.rev, None);
        clean(&dir);
    }

    /// `r` follows a branch that moved.
    #[test]
    fn r_compares_the_sides_where_they_are_now() {
        let (mut app, dir) = app("cmp-again");
        on_branch(&mut app, "topic");
        app.run_compare_action(ContextMenuAction::CompareWithCurrent);
        run(&dir, &["checkout", "-q", "topic"]);
        commit(&dir, "new.txt", "topic three");
        press(&mut app, KeyCode::Char('r'));
        settle(&mut app);
        assert_eq!(files(&app), ["new.txt", "t.txt"]);
        assert_eq!(titles(&app), ["[topic 3]", "main 1"]);
        clean(&dir);
    }

    #[test]
    fn the_same_commit_and_an_empty_side_are_said_in_words() {
        let (mut app, dir) = app("cmp-same");
        run(&dir, &["branch", "twin", "main"]);
        on_branch(&mut app, "twin");
        app.run_compare_action(ContextMenuAction::CompareWithCurrent);
        settle(&mut app);
        let hash = &view(&app).comparison.from[..7];
        assert_eq!(view(&app).no_commits(), Some(format!("main and twin are the same commit, {hash}.")));
        press(&mut app, KeyCode::Esc);
        on_branch(&mut app, "done");
        app.run_compare_action(ContextMenuAction::CompareWithCurrent);
        settle(&mut app);
        assert_eq!(view(&app).no_commits().as_deref(), Some("main has every commit of done."));
        // Nothing to narrow to.
        press(&mut app, KeyCode::Enter);
        assert!(!view(&app).only_commit());
        clean(&dir);
    }

    /// A comparison is left only by Esc and Backspace: another view is
    /// gone to and come back from, and everything is as it was.
    #[test]
    fn the_comparison_is_there_again_in_the_view_it_was_opened_from() {
        let (mut app, dir) = app("cmp-stays");
        on_branch(&mut app, "topic");
        app.run_compare_action(ContextMenuAction::CompareWithCurrent);
        settle(&mut app);
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Enter);
        settle(&mut app);
        press(&mut app, KeyCode::Tab);
        let look = |app: &App| {
            let side = &view(app).side.side;
            (side.selected, side.focus, side.changes.clone(), view(app).only_commit(), titles(app))
        };
        let before = look(&app);
        for (key, lands_on) in [('1', 1), ('t', 4), ('s', 5), ('S', 6), ('u', 7), ('o', 8), ('i', 9), ('6', 10)] {
            press(&mut app, KeyCode::Char(key));
            assert_eq!(app.current_view(), Some(lands_on), "{key}");
            assert!(app.compare.is_none(), "{key}: that view is on screen");
            press(&mut app, KeyCode::Char('b'));
            assert!(matches!(app.mode(), Mode::Compare), "{key}");
            assert_eq!(look(&app), before, "{key}");
        }
        // Remote is another list than the one it lies over.
        press(&mut app, KeyCode::Char('b'));
        assert!(matches!(app.mode(), Mode::Refs) && app.current_view() == Some(3));
        press(&mut app, KeyCode::Char('b'));
        assert!(matches!(app.mode(), Mode::Compare));

        // Out: the commits, the whole comparison, the branches. Gone for good.
        for _ in 0..3 {
            press(&mut app, KeyCode::Backspace);
        }
        assert!(matches!(app.mode(), Mode::Refs));
        press(&mut app, KeyCode::Char('1'));
        press(&mut app, KeyCode::Char('b'));
        assert!(matches!(app.mode(), Mode::Refs) && app.compare.is_none());
        clean(&dir);
    }

    /// Over the commit list, also when Esc of another view leads there;
    /// the key of the list itself changes nothing, as in a merge view.
    #[test]
    fn over_the_commit_list_it_comes_back_with_the_list() {
        let (mut app, dir) = app("cmp-list");
        let root = app.commits.iter().position(|it| it.message == "root").unwrap();
        app.select_commit_idx(root);
        app.run_compare_action(ContextMenuAction::CompareWithDisk);
        press(&mut app, KeyCode::Char('1'));
        assert!(matches!(app.mode(), Mode::Compare));
        for key in ['b', 's', 'S', 'u', 'o', 'i', '6'] {
            press(&mut app, KeyCode::Char(key));
            assert!(app.compare.is_none(), "{key}");
            press(&mut app, KeyCode::Esc);
            assert!(matches!(app.mode(), Mode::Compare), "{key}");
        }
        // A jump to a commit of the list shows the list.
        app.switch_to_bare_view(1);
        assert!(matches!(app.mode(), Mode::Normal) && app.compare.is_none());
        press(&mut app, KeyCode::Char('1'));
        assert!(matches!(app.mode(), Mode::Compare));
        // Another comparison takes its place.
        on_branch(&mut app, "topic");
        app.run_compare_action(ContextMenuAction::CompareWithCurrent);
        press(&mut app, KeyCode::Char('1'));
        assert!(matches!(app.mode(), Mode::Normal) && app.compare.is_none());
        clean(&dir);
    }

    /// Opened over Remote: the key of Branches leads to that half.
    #[test]
    fn the_key_of_branches_finds_a_comparison_over_remote() {
        let (mut app, dir) = app("cmp-remote");
        app.switch_view_to(3);
        let Some(side) = app.refs.as_ref().and_then(|refs| refs.selected()).map(|entry| CompareSide {
            label: entry.name.clone(),
            rev: Some(entry.full_name.clone()),
            is_ref: true,
        }) else {
            panic!("the repository has no remote branch");
        };
        assert!(app.enter_compare(side.clone(), side, true));
        press(&mut app, KeyCode::Char('s'));
        press(&mut app, KeyCode::Char('b'));
        assert!(matches!(app.mode(), Mode::Compare) && app.current_view() == Some(3));
        clean(&dir);
    }

    /// `→` and `←` go between the two sides, from every pane and around
    /// both ends, never to another view; each side keeps its cursor.
    #[test]
    fn arrows_go_between_the_two_sides() {
        let (mut app, dir) = app("cmp-arrows");
        on_branch(&mut app, "topic");
        app.run_compare_action(ContextMenuAction::CompareWithCurrent);
        settle(&mut app);
        press(&mut app, KeyCode::Char('j'));
        for tabs in 0..3 {
            for (key, to) in [(KeyCode::Right, false), (KeyCode::Right, true), (KeyCode::Left, false), (KeyCode::Left, true)] {
                (0..tabs).for_each(|_| press(&mut app, KeyCode::Tab));
                press(&mut app, key);
                assert!(matches!(app.mode(), Mode::Compare), "{tabs} {key:?}");
                assert_eq!(view(&app).shows_to(), to, "{tabs} {key:?}");
                settle(&mut app);
                assert_eq!(view(&app).side.side.selected, usize::from(to), "{tabs} {key:?}");
            }
        }
        clean(&dir);
    }

    /// Names that do not fit are cut, the counts never; a click on the
    /// side that is not shown is told from the rest of the row.
    #[test]
    fn the_title_fits_the_pane_and_is_clicked_by_name() {
        let (mut app, dir) = app("cmp-title");
        run(&dir, &["branch", "feature/a-very-long-name-of-a-branch", "topic"]);
        on_branch(&mut app, "feature/a-very-long-name-of-a-branch");
        app.run_compare_action(ContextMenuAction::CompareWithCurrent);
        settle(&mut app);
        let names = view(&app).title_names(32);
        let wide: usize = names.iter().map(|(text, _)| text.chars().count()).sum();
        assert!(wide + 2 + 4 <= 32, "{names:?}");
        assert!(names[0].0.ends_with(" 2]") && names[1].0 == "main 1", "{names:?}");
        let at = 2 + names[0].0.chars().count() as u16;
        let hit = |column| view(&app).other_side_at(32, column);
        assert!(!hit(3) && !hit(at + 1) && hit(at + 2) && hit(at + 7) && !hit(at + 8));
        clean(&dir);
    }
}

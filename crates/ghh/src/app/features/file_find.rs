//! Find a file in the list of files on screen (ticket G-0038, part F):
//! the Files column beside a patch (commit list, stashes, branches /
//! tags, undo) and the file list of staging. A find bar on the lower
//! border of that pane, as the diff pane has one; `n` / `N` from one
//! matching file to the next, `z` lists only the matching files.
//!
//! The state is part of `DiffLook`, which every one of these panes is
//! drawn with; here are the five views behind "the files pane on
//! screen" and the keys.

use crate::app::App;
use crate::app::editor::history::{InputKind, Walk};
use crate::app::editor::line::{LineEdit, edit_line, insert_text};
use crate::app::features::diff_files::SideFocus;
use crate::app::features::diff_find::FindInput;
use crate::app::features::refs::RefsFocus;
use crate::app::features::staging::StagingFocus;
use crate::app::models::{CommitListFocus, Mode};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;

/// The search of the files pane on screen.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FileFind {
    /// What is searched for in the paths; empty: no search. While the
    /// bar is open, what is typed so far.
    pub text: String,
    /// The bar is open. `kept_scroll` is the row that was picked before.
    pub input: Option<FindInput>,
    /// `z`: only the files whose path has the text are listed.
    pub only: bool,
    /// Said beside the search until the next hop ("from the top").
    pub note: Option<&'static str>,
}

impl FileFind {
    /// A search is kept or being typed.
    pub fn active(&self) -> bool {
        !self.text.is_empty() || self.input.is_some()
    }

    /// The path has the text searched for. Without a search every path
    /// has it.
    pub fn finds(&self, path: &str) -> bool {
        self.text.is_empty() || !path_ranges(path, &self.text).is_empty()
    }

    /// The file is listed: every file, or with `z` only those found.
    pub fn lists(&self, path: &str) -> bool {
        !self.only || self.finds(path)
    }
}

/// Where `text` is in `path`, as character ranges (the end not
/// included). Small letters only find either case, a capital letter in
/// `text` makes case count: as in the diff.
pub fn path_ranges(path: &str, text: &str) -> Vec<(usize, usize)> {
    let exact = text.chars().any(char::is_uppercase);
    let fold = |c: char| if exact { c } else { c.to_lowercase().next().unwrap_or(c) };
    let needle: Vec<char> = text.chars().map(fold).collect();
    let hay: Vec<char> = path.chars().map(fold).collect();
    let mut ranges = Vec::new();
    let mut at = 0;
    while !needle.is_empty() && at + needle.len() <= hay.len() {
        if hay[at..at + needle.len()] == needle[..] {
            ranges.push((at, at + needle.len()));
            at += needle.len();
        } else {
            at += 1;
        }
    }
    ranges
}

/// The files pane of the view on screen, as its keys and the mouse see it.
pub(crate) struct FilesPane {
    /// The path of each file, in the order of the pane.
    pub paths: Vec<String>,
    /// The first row is "All files" (a Files column with several files).
    pub all_row: bool,
    /// The row picked.
    pub row: usize,
    pub rect: Rect,
    /// The first row drawn.
    pub offset: usize,
}

impl FilesPane {
    /// The file of a row; `None` for "All files" and past the end.
    pub fn file_of(&self, row: usize) -> Option<usize> {
        row.checked_sub(usize::from(self.all_row)).filter(|file| *file < self.paths.len())
    }

    /// The row drawn at screen row `y` of the pane, the border not
    /// counted; with `z` on that is a row of those listed.
    pub fn row_at(&self, find: &FileFind, y: u16) -> Option<usize> {
        // Inside the border: the first row is one under its top.
        let at = y.checked_sub(self.rect.y + 1).filter(|_| y + 1 < self.rect.bottom())?;
        self.listed(find).get(self.offset + usize::from(at)).copied()
    }

    /// The rows a search lists, in their order: "All files" always.
    fn listed(&self, find: &FileFind) -> Vec<usize> {
        let first = usize::from(self.all_row);
        (0..first)
            .chain((0..self.paths.len()).filter(|file| find.lists(&self.paths[*file])).map(|file| file + first))
            .collect()
    }

    /// The rows of the files the search finds.
    fn found(&self, find: &FileFind) -> Vec<usize> {
        let first = usize::from(self.all_row);
        (0..self.paths.len()).filter(|file| find.finds(&self.paths[*file])).map(|file| file + first).collect()
    }
}

impl App {
    // ── App impl: the files pane on screen, whichever view shows it ─────

    /// The files pane of the view on screen. `None`: the view has none,
    /// it is hidden, or its files are still read.
    pub(crate) fn files_pane(&self) -> Option<FilesPane> {
        let paths = |files: &[crate::app::models::CommitDiffFile]| files.iter().map(|file| file.path.clone()).collect();
        let column = |files: &crate::app::features::diff_files::DiffFiles| -> Option<FilesPane> {
            Some(FilesPane {
                paths: paths(&files.files),
                all_row: files.files.len() > 1,
                row: files.row(),
                rect: self.files_patch_regions()?.0,
                offset: files.list_state.offset(),
            })
        };
        let pane = match self.mode() {
            Mode::Normal if self.show_commit_diff => {
                let files = self.selected_diff_key().and_then(|key| self.commit_diff_file_cache.get(key))?;
                FilesPane {
                    paths: paths(files),
                    all_row: files.len() > 1,
                    row: self.files_row(),
                    rect: self.commit_files_region()?,
                    offset: self.diff_files_state.offset(),
                }
            }
            Mode::Staging => {
                let staging = self.staging.as_ref()?;
                FilesPane {
                    paths: staging.files.iter().map(|file| file.path.clone()).collect(),
                    all_row: false,
                    row: staging.list_state.selected().unwrap_or(0),
                    rect: self.staging_regions()?.0,
                    offset: staging.list_state.offset(),
                }
            }
            Mode::Stash => column(&self.stash.as_ref()?.files)?,
            Mode::Reflog => column(&self.reflog.as_ref().filter(|view| !view.hide_changes)?.files)?,
            Mode::Refs | Mode::Repos | Mode::Compare => {
                column(&self.side_refs().filter(|refs| !refs.side.hidden && refs.changes_shown())?.side.files)?
            }
            Mode::UndoList => {
                column(&self.undo_view.as_ref().filter(|view| !view.hide_changes && view.changes_shown())?.files)?
            }
            _ => return None,
        };
        (pane.rect.width > 0).then_some(pane)
    }

    /// The keys of the view go to its files pane.
    pub(crate) fn files_pane_focused(&self) -> bool {
        match self.mode() {
            Mode::Normal => self.show_commit_diff && self.commit_list_focus == CommitListFocus::Files,
            Mode::Staging => self.staging.as_ref().is_some_and(|staging| staging.focus == StagingFocus::FileList),
            Mode::Stash => self.stash.as_ref().is_some_and(|stash| stash.focus == SideFocus::Files),
            Mode::Reflog => self.reflog.as_ref().is_some_and(|view| view.focus == SideFocus::Files),
            Mode::Refs | Mode::Repos | Mode::Compare => self.side_refs().is_some_and(|refs| refs.side.focus == RefsFocus::Files),
            Mode::UndoList => self.undo_view.as_ref().is_some_and(|view| view.focus == SideFocus::Files),
            _ => false,
        }
    }

    /// Give the keys of the view to its files pane.
    pub(crate) fn focus_files_pane(&mut self) {
        match self.mode() {
            Mode::Normal => self.commit_list_focus = CommitListFocus::Files,
            Mode::Staging => {
                if let Some(staging) = self.staging.as_mut() {
                    staging.focus = StagingFocus::FileList;
                }
            }
            Mode::Stash => {
                if let Some(stash) = self.stash.as_mut() {
                    stash.focus = SideFocus::Files;
                }
            }
            Mode::Reflog => {
                if let Some(view) = self.reflog.as_mut() {
                    view.focus = SideFocus::Files;
                }
            }
            Mode::Refs | Mode::Repos | Mode::Compare => {
                if let Some(refs) = self.side_refs_mut() {
                    refs.side.focus = RefsFocus::Files;
                }
            }
            Mode::UndoList => {
                if let Some(view) = self.undo_view.as_mut() {
                    view.focus = SideFocus::Files;
                }
            }
            _ => {}
        }
    }

    /// Pick a row of the files pane, as its own keys do: a file of a
    /// Files column narrows the patch to it, "All files" shows all; in
    /// staging the file is selected and its diff read.
    pub(crate) fn pick_files_row(&mut self, row: usize) {
        match self.mode() {
            Mode::Normal => self.select_files_row(row),
            Mode::Staging => {
                let repo = self.repo_path.clone();
                if let Some(staging) = self.staging.as_mut() {
                    let from = staging.list_state.selected().unwrap_or(0);
                    staging.select_by(&repo, row as isize - from as isize);
                }
            }
            Mode::Stash => {
                if let Some(stash) = self.stash.as_mut() {
                    stash.files.select_row(row, &mut stash.diff_scroll);
                }
            }
            Mode::Reflog => {
                if let Some(view) = self.reflog.as_mut() {
                    view.files.select_row(row, &mut view.diff_scroll);
                }
            }
            Mode::Refs | Mode::Repos | Mode::Compare => {
                if let Some(refs) = self.side_refs_mut() {
                    refs.side.files.select_row(row, &mut refs.side.changes_scroll);
                }
            }
            Mode::UndoList => {
                if let Some(view) = self.undo_view.as_mut() {
                    view.files.select_row(row, &mut view.changes_scroll);
                }
            }
            _ => {}
        }
    }

    // ── App impl: going to a file ────────────────────────────────────────

    /// `n` / `N` in the files pane: to the next or the previous file the
    /// search finds, around the ends.
    pub(crate) fn hop_file_match(&mut self, forward: bool) {
        let Some(pane) = self.files_pane() else {
            return;
        };
        let found = pane.found(&self.diff_look.file_find);
        if found.is_empty() {
            return;
        }
        let (to, around) = match forward {
            true => match found.iter().find(|row| **row > pane.row) {
                Some(row) => (*row, false),
                None => (found[0], true),
            },
            false => match found.iter().rev().find(|row| **row < pane.row) {
                Some(row) => (*row, false),
                None => (found[found.len() - 1], true),
            },
        };
        self.diff_look.file_find.note = match (around, forward) {
            (false, _) => None,
            (true, true) => Some("from the top"),
            (true, false) => Some("from the end"),
        };
        self.pick_files_row(to);
    }

    /// With `z` on: move the pick by `delta` rows of what is listed,
    /// stopping at the first and the last.
    fn move_listed_file(&mut self, delta: isize) {
        let Some(pane) = self.files_pane() else {
            return;
        };
        let listed = pane.listed(&self.diff_look.file_find);
        let Some(last) = listed.len().checked_sub(1) else {
            return;
        };
        // A pick that is not listed: as if it stood before the next one.
        let at = listed.partition_point(|row| *row < pane.row);
        let on_it = listed.get(at) == Some(&pane.row);
        let to = match (on_it, delta > 0) {
            (true, _) => at.saturating_add_signed(delta),
            (false, true) => at.saturating_add_signed(delta - 1),
            (false, false) => at.saturating_add_signed(delta),
        };
        self.pick_files_row(listed[to.min(last)]);
    }

    /// `z` in the files pane, with a search: only the files found, or
    /// all files again.
    pub(crate) fn toggle_file_filter(&mut self) {
        let find = &mut self.diff_look.file_find;
        find.only = !find.only && !find.text.is_empty();
        // A pick that is not listed any more: the next file that is.
        if find.only
            && let Some(pane) = self.files_pane()
            && !pane.listed(&self.diff_look.file_find).contains(&pane.row)
        {
            self.move_listed_file(1);
        }
    }

    /// `Z` in the files pane: no search any more.
    pub(crate) fn drop_file_find(&mut self) {
        self.diff_look.file_find = FileFind::default();
    }

    // ── App impl: the find bar ───────────────────────────────────────────

    /// The find bar of the files pane is open and on screen.
    pub(crate) fn file_find_typing(&self) -> bool {
        self.diff_look.file_find.input.is_some() && self.files_pane().is_some()
    }

    /// `/` in the files pane, "Find file" of the menu: open the bar,
    /// empty; the keys of the view go to the files pane.
    pub(crate) fn open_file_find(&mut self) {
        let Some(pane) = self.files_pane() else {
            return;
        };
        self.focus_files_pane();
        let find = &mut self.diff_look.file_find;
        find.input = Some(FindInput {
            cursor: 0,
            kept_text: std::mem::take(&mut find.text),
            kept_scroll: pane.row,
            walk: None,
        });
        find.note = None;
    }

    /// The text of the bar changed: pick the first file found at or
    /// after the row that was picked when the bar was opened.
    fn file_find_typed(&mut self) {
        let Some(kept) = self.diff_look.file_find.input.as_ref().map(|input| input.kept_scroll) else {
            return;
        };
        let Some(pane) = self.files_pane() else {
            return;
        };
        let found = match self.diff_look.file_find.text.is_empty() {
            true => Vec::new(),
            false => pane.found(&self.diff_look.file_find),
        };
        let to = found.iter().find(|row| **row >= kept).or(found.first()).copied().unwrap_or(kept);
        if to != pane.row {
            self.pick_files_row(to);
        }
    }

    /// `Esc` in the bar, or `Enter` on an empty one: the search and the
    /// pick from before it was opened.
    fn cancel_file_find(&mut self) {
        let Some(input) = self.diff_look.file_find.input.take() else {
            return;
        };
        self.diff_look.file_find.text = input.kept_text;
        if self.diff_look.file_find.text.is_empty() {
            self.diff_look.file_find.only = false;
        }
        if self.files_pane().is_some_and(|pane| pane.row != input.kept_scroll) {
            self.pick_files_row(input.kept_scroll);
        }
    }

    /// A key while the bar is open. `true`: quit ghh (`Ctrl+C`).
    pub(crate) fn handle_file_find_input(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('c') if ctrl => return true,
            KeyCode::Char('v') if ctrl => self.paste_from_clipboard(),
            KeyCode::Esc => self.cancel_file_find(),
            KeyCode::Enter if self.diff_look.file_find.text.is_empty() => self.cancel_file_find(),
            KeyCode::Enter => {
                self.diff_look.file_find.input = None;
                let text = self.diff_look.file_find.text.clone();
                self.input_history.add(InputKind::Find, &text);
            }
            KeyCode::Up | KeyCode::Down => {
                let earlier = self.input_history.entries(InputKind::Find);
                let find = &mut self.diff_look.file_find;
                let Some(input) = find.input.as_mut() else {
                    return false;
                };
                let walk = input.walk.get_or_insert_with(|| Walk::new(find.text.clone(), earlier));
                find.text = match walk.step(key.code == KeyCode::Up) {
                    Some(text) => text.to_string(),
                    None => walk.draft.clone(),
                };
                input.cursor = find.text.chars().count();
                self.file_find_typed();
            }
            _ => {
                let find = &mut self.diff_look.file_find;
                let Some(input) = find.input.as_mut() else {
                    return false;
                };
                if edit_line(&mut find.text, &mut input.cursor, key) == LineEdit::Changed {
                    input.walk = None;
                    self.file_find_typed();
                }
            }
        }
        false
    }

    /// Pasted text goes into the open bar, as one line.
    pub(crate) fn paste_file_find(&mut self, text: &str) {
        let find = &mut self.diff_look.file_find;
        if let Some(input) = find.input.as_mut() {
            insert_text(&mut find.text, &mut input.cursor, text);
            input.walk = None;
            self.file_find_typed();
        }
    }

    /// The keys of the file search outside the bar, all with the keys of
    /// the view in its files pane: `/` opens the bar, `n` / `N`, `z` and
    /// `Z` act on a search that is kept (`Esc` drops it as `Z` does), `.`
    /// opens the menu of the file.
    /// With `z` on, the keys that move the pick go through the files
    /// listed. `true`: the key was one of these.
    pub(crate) fn handle_file_find_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            || !self.files_pane_focused()
            || self.files_pane().is_none()
        {
            return false;
        }
        let searched = !self.diff_look.file_find.text.is_empty();
        let only = self.diff_look.file_find.only;
        // In the stashes `p` pops; elsewhere it pages.
        let pages = !matches!(self.mode(), Mode::Stash);
        match key.code {
            KeyCode::Char('/') => self.open_file_find(),
            KeyCode::Char('.') => self.open_file_menu_for_pick(),
            KeyCode::Char('n') if searched => self.hop_file_match(true),
            KeyCode::Char('N') if searched => self.hop_file_match(false),
            KeyCode::Char('z') if searched => self.toggle_file_filter(),
            // `Esc` first ends the search that is kept; the next one is
            // the view's own (the focus back to its list).
            KeyCode::Char('Z') | KeyCode::Esc if searched => self.drop_file_find(),
            KeyCode::Down | KeyCode::Char('j') if only => self.move_listed_file(1),
            KeyCode::Up | KeyCode::Char('k') if only => self.move_listed_file(-1),
            KeyCode::PageDown if only => self.move_listed_file(10),
            KeyCode::PageUp if only => self.move_listed_file(-10),
            KeyCode::Char('p') if only && pages => self.move_listed_file(10),
            KeyCode::Char('P') if only && pages => self.move_listed_file(-10),
            KeyCode::Home | KeyCode::Char('g') if only => self.move_listed_file(isize::MIN),
            KeyCode::End | KeyCode::Char('G') if only => self.move_listed_file(isize::MAX),
            _ => return false,
        }
        true
    }

    /// The mouse in the files pane while `z` is on: the rows are those
    /// listed, not those the view counts. A click picks the file under
    /// it, the wheel moves the pick. `true`: the event was dealt with.
    pub(crate) fn mouse_in_filtered_files(&mut self, column: u16, row: u16, click: bool, wheel: isize) -> bool {
        if !self.diff_look.file_find.only {
            return false;
        }
        let Some(pane) = self.files_pane() else {
            return false;
        };
        if !Self::rect_contains(pane.rect, column, row) {
            return false;
        }
        if wheel != 0 {
            self.move_listed_file(wheel);
        } else if click {
            self.focus_files_pane();
            if let Some(to) = pane.row_at(&self.diff_look.file_find, row) {
                self.pick_files_row(to);
            }
        } else {
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_found_by_any_part_of_it_with_smart_case() {
        assert_eq!(path_ranges("src/App/app.rs", "app"), [(4, 7), (8, 11)]);
        assert_eq!(path_ranges("src/App/app.rs", "App"), [(4, 7)]);
        assert_eq!(path_ranges("src/a.rs", ""), []);
        assert_eq!(path_ranges("src/a.rs", "zz"), []);
        let mut find = FileFind::default();
        assert!(find.finds("anything") && find.lists("anything") && !find.active());
        find.text = "app".into();
        assert!(find.finds("src/app.rs") && !find.finds("src/main.rs"));
        assert!(find.lists("src/main.rs"), "found or not, listed without z");
        find.only = true;
        assert!(find.lists("src/app.rs") && !find.lists("src/main.rs"));
    }

    /// Rows of a pane with "All files": what a search lists and finds.
    #[test]
    fn rows_listed_and_found_keep_all_files_first() {
        let pane = FilesPane {
            paths: ["src/app.rs", "README.md", "src/app/mod.rs"].map(String::from).to_vec(),
            all_row: true,
            row: 0,
            rect: Rect::default(),
            offset: 0,
        };
        let mut find = FileFind { text: "app".into(), ..Default::default() };
        assert_eq!(pane.found(&find), [1, 3]);
        assert_eq!(pane.listed(&find), [0, 1, 2, 3]);
        find.only = true;
        assert_eq!(pane.listed(&find), [0, 1, 3]);
        assert_eq!((pane.file_of(0), pane.file_of(3), pane.file_of(4)), (None, Some(2), None));
    }
}

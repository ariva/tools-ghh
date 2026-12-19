//! Stash screen (`Mode::Stash`): stash list on the left, the selected stash's
//! patch on the right, details at the bottom; apply / pop / drop actions.

use crate::app::App;
use crate::app::features::diff_files::{DiffFiles, SideFocus};
use crate::app::models::{ConfirmAction, Mode};
use crate::git::{self, StashEntry};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::widgets::ListState;
use std::path::Path;

/// What the stash screen shows: the list, and the patch and stat of the
/// selected stash.
pub struct StashState {
    /// Newest first, as `git stash list` gives them: row 0 is `stash@{0}`.
    pub entries: Vec<StashEntry>,
    pub list_state: ListState,
    /// The patch of the selected stash, or one line with the error.
    pub diff_lines: Vec<String>,
    /// First line shown of the patch, or of the picked file's part of it.
    pub diff_scroll: usize,
    /// The files of the patch and the one picked in the Files column.
    pub files: DiffFiles,
    /// `git stash show --stat` lines, summary line first.
    pub stat_lines: Vec<String>,
    /// The pane the movement keys drive (Tab).
    pub focus: SideFocus,
}

impl StashState {
    /// The stashes of the repository, the first one selected.
    pub fn new(repo_path: &Path) -> git::Result<Self> {
        let mut state = Self {
            entries: Vec::new(),
            list_state: ListState::default(),
            diff_lines: Vec::new(),
            diff_scroll: 0,
            files: DiffFiles::default(),
            stat_lines: Vec::new(),
            focus: SideFocus::List,
        };
        state.reload(repo_path)?;
        Ok(state)
    }

    /// Re-read the stash list, keeping the cursor near where it was.
    pub fn reload(&mut self, repo_path: &Path) -> git::Result<()> {
        self.entries = git::list_stashes(repo_path)?;
        let selected = self.list_state.selected().unwrap_or(0);
        self.select(repo_path, selected);
        Ok(())
    }

    /// The stash under the cursor; `None` when the list is empty.
    pub fn selected(&self) -> Option<&StashEntry> {
        self.list_state.selected().and_then(|i| self.entries.get(i))
    }

    /// Select row `index` (clamped) and load its patch + stat.
    pub fn select(&mut self, repo_path: &Path, index: usize) {
        self.diff_scroll = 0;
        self.diff_lines.clear();
        self.files.clear();
        self.stat_lines.clear();
        if self.entries.is_empty() {
            self.list_state.select(None);
            return;
        }
        self.list_state
            .select(Some(index.min(self.entries.len() - 1)));
        let hash = self.selected().map(|e| e.hash.clone()).unwrap_or_default();
        self.diff_lines = match git::stash_patch(repo_path, &hash) {
            Ok(patch) => patch.lines().map(String::from).collect(),
            Err(e) => vec![format!("Error loading stash: {e}")],
        };
        self.files.set(&self.diff_lines);
        if let Ok(stat) = git::stash_stat(repo_path, &hash) {
            self.stat_lines = stat.lines().map(|l| l.trim().to_string()).collect();
            // Summary ("N files changed, …") is last in git's output; show it first.
            self.stat_lines.rotate_right(1);
        }
    }

    /// The patch lines the Changes pane shows: all, or the picked file's.
    pub fn shown_lines(&self) -> &[String] {
        self.files.shown(&self.diff_lines)
    }

    /// Scroll the patch by `delta` lines, stopping at its first and last line.
    pub fn scroll_diff(&mut self, delta: isize) {
        let max = self.shown_lines().len().saturating_sub(1);
        self.diff_scroll = self.diff_scroll.saturating_add_signed(delta).min(max);
    }
}

impl App {
    /// Open the stash view (`5` or `S`). An empty list opens too and says so.
    pub(crate) fn enter_stash(&mut self) {
        match StashState::new(&self.repo_path) {
            Ok(state) => {
                self.status_message = state.entries.is_empty().then(|| {
                    match git::is_bare(&self.repo_path) {
                        true => "No stashes: this repository has no working tree (it is bare).".to_string(),
                        false => "No stashes.".to_string(),
                    }
                });
                self.stash = Some(state);
                self.nav.push(Mode::Stash);
            }
            Err(e) => self.status_message = Some(format!("Error loading stashes: {e}")),
        }
    }

    /// The menu of the stash under the cursor, at cell (`x`, `y`): every
    /// entry is a key of the list. Without a stash: a new one only.
    pub(crate) fn open_stash_menu(&mut self, x: u16, y: u16) {
        use crate::app::models::ContextMenuAction as Entry;
        let mut actions = Vec::new();
        let selected = self.stash.as_ref().is_some_and(|stash| stash.selected().is_some());
        if selected {
            actions.extend([
                Entry::key("Copy the stash's name (stash@{n})  y", KeyCode::Char('y'), "copy"),
                Entry::CopyDetails,
            ]);
            actions.extend(self.copy_diff_entry());
            actions.extend([
                Entry::key("Apply, keep the stash  a", KeyCode::Char('a'), "apply"),
                Entry::key("Pop: apply and drop\u{2026}  p", KeyCode::Char('p'), "apply"),
            ]);
        }
        actions.push(Entry::key("Stash the uncommitted changes\u{2026}  W", KeyCode::Char('W'), "create"));
        if selected {
            actions.push(Entry::danger_key("Drop this stash\u{2026}  d", KeyCode::Char('d'), "deletes"));
        }
        self.open_context_menu(x, y, actions);
    }

    /// Keys of the stash view. `true`: quit ghh.
    pub(crate) fn handle_stash(&mut self, key: KeyEvent) -> bool {
        if self.handle_view_key(key) {
            return false;
        }
        let repo_path = self.repo_path.clone();
        let regions = self.stash_regions();
        // A page of the pane that has the focus.
        let page_of = |pane: Option<ratatui::layout::Rect>| {
            pane.map_or(10, crate::app::layout::pane_page_step) as isize
        };
        let side = self.files_patch_regions();
        let pages = [
            page_of(regions.map(|(list, ..)| list)),
            page_of(side.map(|(files, _)| files)),
            page_of(side.map(|(_, patch)| patch)),
        ];
        let Some(stash) = self.stash.as_mut() else {
            self.nav.reset(Mode::Normal);
            return false;
        };
        // `select` clamps, so MIN / MAX below mean the first / last row.
        let row = stash.list_state.selected().unwrap_or(0);
        // j/k, g/G and PgUp/PgDn drive whichever pane has focus.
        let step = |stash: &mut StashState, delta: isize| match stash.focus {
            SideFocus::List => stash.select(&repo_path, row.saturating_add_signed(delta)),
            SideFocus::Files => stash.files.move_row(delta, &mut stash.diff_scroll),
            SideFocus::Changes => stash.scroll_diff(delta),
        };
        let page = pages[stash.focus as usize];
        match key.code {
            KeyCode::Char('q') => return true,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return true,
            KeyCode::Esc | KeyCode::Backspace => {
                self.stash = None;
                self.nav.pop();
                self.status_message = None;
                self.refresh_working_tree();
                self.resume_compare();
            }
            KeyCode::Tab | KeyCode::BackTab => {
                stash.focus = stash.focus.next(key.code == KeyCode::Tab)
            }
            KeyCode::Down | KeyCode::Char('j') => step(stash, 1),
            KeyCode::Up | KeyCode::Char('k') => step(stash, -1),
            KeyCode::Char('g') | KeyCode::Home => step(stash, isize::MIN),
            KeyCode::Char('G') | KeyCode::End => step(stash, isize::MAX),
            // The focused pane, as in every view. (p is pop here.)
            KeyCode::PageDown => step(stash, page),
            KeyCode::PageUp => step(stash, -page),
            KeyCode::Char('r') => {
                let result = stash.reload(&repo_path);
                self.status_message = Some(match result {
                    Ok(()) => "Stash list reloaded.".into(),
                    Err(e) => format!("Reload error: {e}"),
                });
            }
            // A new stash of the uncommitted changes, as in staging.
            KeyCode::Char('W') => self.request_stash(false),
            KeyCode::Char('a') => {
                if let Some(entry) = stash.selected().cloned() {
                    self.execute_stash_apply(entry, false);
                }
            }
            // Pop asks with Yes selected; drop, below, with No.
            KeyCode::Char('p') => {
                if let Some(entry) = stash.selected().cloned() {
                    self.nav
                        .push(Mode::Confirm(ConfirmAction::StashPop { entry }, true));
                }
            }
            KeyCode::Char('d') => {
                if let Some(entry) = stash.selected().cloned() {
                    self.nav
                        .push(Mode::Confirm(ConfirmAction::StashDrop { entry }, false));
                }
            }
            KeyCode::Char('y') => {
                if let Some(name) = stash.selected().map(|entry| entry.name.clone()) {
                    self.copy_text(&name, &name);
                }
            }
            // From the list; the Files column and the patch have their
            // own (`handle_file_find_key`, `handle_diff_find_key`).
            KeyCode::Char('.') => {
                if let Some((list, ..)) = regions {
                    self.open_stash_menu(list.x.saturating_add(1), list.y.saturating_add(1));
                }
            }
            _ => {}
        }
        false
    }

    /// Put the stash into the working tree; `pop` also removes it from the
    /// list when that worked. Both are recorded for undo: `U` puts a
    /// popped stash back into the list, and takes the changes of an
    /// applied one out of the working tree again.
    pub(crate) fn execute_stash_apply(&mut self, entry: StashEntry, pop: bool) {
        let verb = if pop { "Popped" } else { "Applied" };
        let repo = self.repo_path.clone();
        // For the undo of an apply: the uncommitted changes as they are now.
        let before = (!pop).then(|| git::snapshot_changes(&repo));
        let result = git::stash_apply(&repo, &entry, pop);
        let mut undo = false;
        if let (Some(Ok(before)), Ok(())) = (before, &result)
            && let Ok(after) = git::snapshot_changes(&repo)
        {
            self.undo.record(
                &repo,
                crate::app::features::undo::UndoAction::StashApplied {
                    stash: entry.hash.clone(),
                    message: entry.message.clone(),
                    before,
                    after,
                    paths: git::files_between(&repo, &format!("{}^1", entry.hash), &entry.hash),
                    new_files: git::stash_new_files(&repo, &entry.hash),
                },
            );
            undo = true;
        }
        // git keeps the stash when it does not apply cleanly: only one
        // that left the list is recorded.
        let gone = pop
            && result.is_ok()
            && git::list_stashes(&repo).is_ok_and(|list| list.iter().all(|stash| stash.hash != entry.hash));
        if gone {
            self.undo.record(
                &repo,
                crate::app::features::undo::UndoAction::StashPopped {
                    hash: entry.hash.clone(),
                    message: entry.message.clone(),
                },
            );
        }
        self.finish_stash_action(
            result,
            format!(
                "{verb} {} to the working tree.{}",
                entry.name,
                if gone || undo { " U: undo" } else { "" }
            ),
        );
    }

    /// Drop the stash (the confirm was answered Yes). Recorded for undo:
    /// `U` puts it back while its commit still exists.
    pub(crate) fn execute_stash_drop(&mut self, entry: StashEntry) {
        let result = git::stash_drop(&self.repo_path, &entry);
        if result.is_ok() {
            let repo = self.repo_path.clone();
            self.undo.record(
                &repo,
                crate::app::features::undo::UndoAction::StashDropped {
                    hash: entry.hash.clone(),
                    message: entry.message.clone(),
                },
            );
        }
        self.finish_stash_action(
            result,
            format!("Dropped {} ({}). U: undo", entry.name, &entry.hash[..7]),
        );
    }

    /// After apply / pop / drop: the list is read again and the status line
    /// says `done`, or the error.
    fn finish_stash_action(&mut self, result: git::Result<()>, done: String) {
        // Reload either way: a failed pop keeps the stash, an external change shifts it.
        if let Some(stash) = self.stash.as_mut() {
            let _ = stash.reload(&self.repo_path);
        }
        self.status_message = Some(match result {
            Ok(()) => done,
            Err(e) => format!("Stash error: {e}"),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::features::undo::UndoAction;
    use crate::git::refs::testing::{commit, repo, run};
    use ratatui::layout::Rect;
    use std::path::PathBuf;

    /// The stash view open on the test repository with `count` stashes:
    /// stash `n` writes "stash n" into a.txt and is called "idea n". The
    /// newest (`count`) is `stash@{0}`, the first row.
    fn app(name: &str, count: usize) -> (App, PathBuf) {
        let dir = repo(name);
        for n in 1..=count {
            std::fs::write(dir.join("a.txt"), format!("stash {n}\n")).unwrap();
            run(&dir, &["stash", "push", "-q", "-m", &format!("idea {n}")]);
        }
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        press(&mut app, KeyCode::Char('5'));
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

    /// The selected row of the stash list.
    fn row(app: &App) -> Option<usize> {
        app.stash.as_ref().unwrap().list_state.selected()
    }

    /// Messages of the stashes in the repository, newest first.
    fn stashes(dir: &Path) -> Vec<String> {
        let list = git::list_stashes(dir).unwrap();
        list.into_iter().map(|entry| entry.message).collect()
    }

    /// The content of a file of the working tree.
    fn file(dir: &Path, name: &str) -> String {
        std::fs::read_to_string(dir.join(name)).unwrap()
    }

    /// A bare repository (a mirror, `linux.git`) has no working tree and
    /// so no stashes: the view opens and says so, and the arrows go
    /// through it to the next view — it was an error that left the user
    /// in the commit list, with the views after Stashes out of reach.
    #[test]
    fn a_bare_repository_opens_the_stash_view_empty() {
        let dir = crate::git::refs::testing::repo("stash-bare");
        let bare = dir.parent().unwrap().join("origin.git");
        crate::git::refs::testing::run(&dir, &["push", "-q", "origin", "main"]);
        assert!(git::is_bare(&bare) && !git::is_bare(&dir));
        assert!(git::list_stashes(&bare).unwrap().is_empty());

        let mut app = App::new(bare, true);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        press(&mut app, KeyCode::Char('5'));
        assert!(matches!(app.mode(), Mode::Stash), "{:?}", app.status_message);
        assert_eq!(
            status(&app),
            "No stashes: this repository has no working tree (it is bare)."
        );
        // On to the next view of the strip, and back.
        press(&mut app, KeyCode::Right);
        assert!(!matches!(app.mode(), Mode::Stash | Mode::Normal), "{:?}", app.mode());
        press(&mut app, KeyCode::Left);
        assert!(matches!(app.mode(), Mode::Stash));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn an_empty_stash_list_says_so_and_its_keys_do_nothing() {
        let (mut app, dir) = app("stash-empty", 0);
        assert!(matches!(app.mode(), Mode::Stash));
        assert_eq!(status(&app), "No stashes.");
        let stash = app.stash.as_ref().unwrap();
        assert!(stash.entries.is_empty() && stash.selected().is_none());
        assert!(stash.diff_lines.is_empty() && stash.stat_lines.is_empty());
        for key in ['a', 'p', 'd', 'j', 'k', 'g', 'G'] {
            press(&mut app, KeyCode::Char(key));
            assert!(matches!(app.mode(), Mode::Stash), "{key} opens nothing");
            assert_eq!(row(&app), None);
        }
        assert_eq!(app.undo.len(), 0);
        assert!(git::load_status(&dir).unwrap().is_empty(), "nothing applied");
        cleanup(&dir);
    }

    /// The list is newest first; the cursor stops at both ends and the
    /// two other panes show the stash it is on: its patch, and its stat
    /// with the summary line first.
    #[test]
    fn the_cursor_moves_through_the_stashes_and_shows_the_selected_one() {
        let (mut app, dir) = app("stash-move", 3);
        assert_eq!(status(&app), "", "stashes listed: nothing to say");
        let shown = |app: &App| {
            let stash = app.stash.as_ref().unwrap();
            let entry = stash.selected().unwrap();
            (entry.name.clone(), entry.message.clone(), stash.diff_lines.join("\n"))
        };
        let (name, message, patch) = shown(&app);
        assert_eq!(name, "stash@{0}");
        assert!(message.ends_with("idea 3"), "{message}");
        assert!(patch.contains("+stash 3") && patch.contains("-root"), "{patch}");
        let stat = &app.stash.as_ref().unwrap().stat_lines;
        assert!(stat[0].starts_with("1 file changed"), "summary first: {stat:?}");
        assert!(stat[1].starts_with("a.txt"), "{stat:?}");

        press(&mut app, KeyCode::Char('j'));
        assert_eq!(row(&app), Some(1));
        assert!(shown(&app).2.contains("+stash 2"));
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        assert_eq!(row(&app), Some(2), "stops at the last stash");
        assert!(shown(&app).1.ends_with("idea 1"));
        press(&mut app, KeyCode::Char('k'));
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Up);
        assert_eq!(row(&app), Some(0), "stops at the first stash");
        press(&mut app, KeyCode::Char('G'));
        assert_eq!(row(&app), Some(2));
        press(&mut app, KeyCode::Char('g'));
        assert_eq!(row(&app), Some(0));
        press(&mut app, KeyCode::End);
        assert_eq!(row(&app), Some(2));
        press(&mut app, KeyCode::Home);
        assert_eq!(row(&app), Some(0));
        // Moving starts the patch of the next stash at its top.
        app.stash.as_mut().unwrap().diff_scroll = 3;
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.stash.as_ref().unwrap().diff_scroll, 0);
        cleanup(&dir);
    }

    /// Tab goes from the list to the Files column and on to the patch,
    /// which then takes j/k, g/G and PgUp/PgDn; the list does not move
    /// then. The scroll stops at the last line.
    #[test]
    fn tab_gives_the_moving_keys_to_the_changes() {
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 160, 40))));
        let (mut app, dir) = app("stash-tab", 3);
        let scroll = |app: &App| app.stash.as_ref().unwrap().diff_scroll;
        let focus = |app: &App| app.stash.as_ref().unwrap().focus;
        let focused = |app: &App| focus(app) == SideFocus::Changes;

        // The list has the keys first: a page there moves the selection.
        assert_eq!(focus(&app), SideFocus::List);
        press(&mut app, KeyCode::PageDown);
        assert_eq!((row(&app), scroll(&app)), (Some(2), 0));
        press(&mut app, KeyCode::PageUp);
        assert_eq!(row(&app), Some(0));

        app.stash.as_mut().unwrap().diff_lines = (0..200).map(|n| format!("line {n}")).collect();
        press(&mut app, KeyCode::Tab);
        assert_eq!(focus(&app), SideFocus::Files);
        // One file in this stash: nothing to pick, nothing moves.
        press(&mut app, KeyCode::Char('j'));
        assert_eq!((row(&app), scroll(&app)), (Some(0), 0));
        press(&mut app, KeyCode::Tab);
        assert!(focused(&app));
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Down);
        assert_eq!((row(&app), scroll(&app)), (Some(0), 2), "the list stays");
        press(&mut app, KeyCode::Char('k'));
        assert_eq!(scroll(&app), 1);
        press(&mut app, KeyCode::PageDown);
        let page = scroll(&app) - 1;
        assert!(page > 1, "a page is more than a line: {page}");
        press(&mut app, KeyCode::PageUp);
        assert_eq!(scroll(&app), 1);
        press(&mut app, KeyCode::Char('G'));
        assert_eq!(scroll(&app), 199, "stops at the last line");
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(scroll(&app), 199);
        press(&mut app, KeyCode::Char('g'));
        press(&mut app, KeyCode::Char('k'));
        assert_eq!(scroll(&app), 0);
        assert_eq!(row(&app), Some(0));

        // p is pop in this view, not a page.
        press(&mut app, KeyCode::Char('p'));
        assert!(matches!(app.mode(), Mode::Confirm(ConfirmAction::StashPop { .. }, _)));
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::BackTab);
        assert_eq!(focus(&app), SideFocus::Files);
        press(&mut app, KeyCode::BackTab);
        assert_eq!(focus(&app), SideFocus::List);
        cleanup(&dir);
    }

    /// The Files column lists the files of the selected stash, untracked
    /// ones too. A file picked there narrows the Changes pane to it; "All
    /// files" and another stash show everything again.
    #[test]
    fn a_file_picked_in_the_files_column_narrows_the_changes() {
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 160, 40))));
        let dir = repo("stash-files");
        std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
        std::fs::write(dir.join("new.txt"), "one\ntwo\n").unwrap();
        run(&dir, &["stash", "push", "-q", "-u", "-m", "two files"]);
        std::fs::write(dir.join("a.txt"), "again\n").unwrap();
        run(&dir, &["stash", "push", "-q", "-m", "one file"]);
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        press(&mut app, KeyCode::Char('5'));
        fn stash(app: &App) -> &StashState {
            app.stash.as_ref().unwrap()
        }
        let paths = |app: &App| -> Vec<String> {
            stash(app).files.files.iter().map(|file| file.path.clone()).collect()
        };
        assert_eq!(paths(&app), ["a.txt"], "the newest stash");
        assert_eq!(stash(&app).files.rows(), 1, "one file: no All files row");

        press(&mut app, KeyCode::Char('j'));
        assert_eq!(paths(&app), ["a.txt", "new.txt"]);
        let all = stash(&app).diff_lines.len();
        assert_eq!(stash(&app).shown_lines().len(), all);

        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Char('G'));
        assert_eq!(stash(&app).files.only(), Some(1), "the last file");
        let shown = stash(&app).shown_lines().join("\n");
        assert!(shown.contains("+two") && !shown.contains("changed"), "{shown}");
        assert_eq!(row(&app), Some(1), "the stash stays selected");
        // The patch pane scrolls inside the file only.
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Char('G'));
        assert_eq!(stash(&app).diff_scroll, stash(&app).shown_lines().len() - 1);
        press(&mut app, KeyCode::BackTab);
        press(&mut app, KeyCode::Char('k'));
        assert_eq!((stash(&app).files.only(), stash(&app).diff_scroll), (Some(0), 0));
        // All files: everything again, at the file left.
        press(&mut app, KeyCode::Char('g'));
        assert_eq!(stash(&app).files.only(), None);
        assert_eq!(stash(&app).shown_lines().len(), all);

        // Another stash: its own files, nothing picked.
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::BackTab);
        press(&mut app, KeyCode::Char('k'));
        assert_eq!((row(&app), stash(&app).files.only()), (Some(0), None));
        assert_eq!(paths(&app), ["a.txt"]);
        // Apply, pop and drop are about the stash, whatever file is shown.
        press(&mut app, KeyCode::Char('d'));
        assert!(matches!(app.mode(), Mode::Confirm(ConfirmAction::StashDrop { .. }, false)));
        cleanup(&dir);
    }

    /// `a` asks nothing: the changes are in the working tree and the stash
    /// stays in the list.
    #[test]
    fn a_applies_the_stash_and_keeps_it() {
        let (mut app, dir) = app("stash-apply", 2);
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Char('a'));
        assert!(matches!(app.mode(), Mode::Stash), "no question");
        assert_eq!(file(&dir, "a.txt"), "stash 1\n", "the selected one, not the newest");
        assert_eq!(status(&app), "Applied stash@{1} to the working tree. U: undo");
        assert_eq!(stashes(&dir).len(), 2, "kept");
        assert_eq!(app.stash.as_ref().unwrap().entries.len(), 2);
        cleanup(&dir);
    }

    /// An apply is recorded: `U` takes the changes of the stash out of
    /// the working tree again and leaves the stash in the list. Changes
    /// that were there before the apply stay. Not once a file of the
    /// stash was changed again: the undo would overwrite that.
    #[test]
    fn u_takes_an_applied_stash_out_of_the_working_tree_again() {
        let (mut app, dir) = app("stash-apply-undo", 1);
        let undo = |app: &mut App| {
            press(app, KeyCode::Char('U'));
            press(app, KeyCode::Enter);
        };
        let clean = |dir: &Path| git::load_status(dir).unwrap().is_empty();

        // On a clean tree.
        press(&mut app, KeyCode::Char('a'));
        assert_eq!(file(&dir, "a.txt"), "stash 1\n");
        let entry = app.undo.last().unwrap().clone();
        assert!(entry.action.title().starts_with("Applied stash "), "{}", entry.action.title());
        assert_eq!(entry.action.blocked(&dir), None);
        undo(&mut app);
        assert!(status(&app).starts_with("Undone: The changes of stash"), "{}", status(&app));
        assert!(clean(&dir) && file(&dir, "a.txt") == "root\n");
        assert_eq!((stashes(&dir).len(), app.undo.len()), (1, 0), "the stash stays");

        // Over a change of another file, one of them staged: both stay.
        std::fs::write(dir.join("b.txt"), "mine\n").unwrap();
        std::fs::write(dir.join("mine.txt"), "staged\n").unwrap();
        run(&dir, &["add", "mine.txt"]);
        press(&mut app, KeyCode::Char('a'));
        assert_eq!(file(&dir, "a.txt"), "stash 1\n", "{}", status(&app));
        undo(&mut app);
        assert_eq!((file(&dir, "a.txt").as_str(), file(&dir, "b.txt").as_str()), ("root\n", "mine\n"));
        assert!(git::has_staged_changes(&dir), "what was staged before is staged");
        run(&dir, &["reset", "-q", "--hard"]);

        // A file of the stash edited after the apply: refused.
        press(&mut app, KeyCode::Char('a'));
        std::fs::write(dir.join("a.txt"), "worked on\n").unwrap();
        press(&mut app, KeyCode::Char('U'));
        assert!(matches!(app.mode(), Mode::Stash), "no question");
        assert!(status(&app).contains("a.txt was changed since the apply"), "{}", status(&app));
        assert_eq!(file(&dir, "a.txt"), "worked on\n");
        cleanup(&dir);
    }

    /// A stash with a new file, staged or untracked when it was made: the
    /// undo of its apply deletes the file again and leaves nothing staged.
    #[test]
    fn the_undo_of_an_apply_removes_the_new_files_of_the_stash() {
        let dir = repo("stash-apply-new");
        std::fs::write(dir.join("added.txt"), "staged\n").unwrap();
        run(&dir, &["add", "added.txt"]);
        std::fs::write(dir.join("loose.txt"), "untracked\n").unwrap();
        run(&dir, &["stash", "push", "-q", "-u", "-m", "new files"]);
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        press(&mut app, KeyCode::Char('5'));
        press(&mut app, KeyCode::Char('a'));
        assert!(dir.join("added.txt").exists() && dir.join("loose.txt").exists(), "{}", status(&app));

        // The untracked one changed since: refused, both still there.
        std::fs::write(dir.join("loose.txt"), "more\n").unwrap();
        press(&mut app, KeyCode::Char('U'));
        assert!(status(&app).contains("loose.txt was changed since the apply"), "{}", status(&app));
        std::fs::write(dir.join("loose.txt"), "untracked\n").unwrap();

        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Enter);
        assert!(!dir.join("added.txt").exists() && !dir.join("loose.txt").exists(), "{}", status(&app));
        assert!(git::load_status(&dir).unwrap().is_empty(), "nothing staged, nothing changed");
        assert_eq!(stashes(&dir).len(), 1);
        cleanup(&dir);
    }

    /// `p` asks first — a plain question, Yes preselected, the stash named;
    /// No changes nothing; Yes applies the stash and removes it.
    #[test]
    fn p_asks_then_pops_the_stash() {
        let (mut app, dir) = app("stash-pop", 2);
        press(&mut app, KeyCode::Char('p'));
        let Mode::Confirm(action @ ConfirmAction::StashPop { .. }, yes) = app.mode().clone() else {
            panic!("no question: {:?}", app.mode());
        };
        assert!(yes && !action.is_dangerous(), "plain question, Yes preselected");
        let text = action.prompt_lines().join("\n");
        assert!(text.contains("Pop stash@{0}?") && text.contains("idea 2"), "{text}");
        assert!(text.contains("kept if it conflicts"), "{text}");

        for no in [KeyCode::Char('n'), KeyCode::Esc] {
            press(&mut app, no);
            assert!(matches!(app.mode(), Mode::Stash));
            assert_eq!(stashes(&dir).len(), 2);
            assert_eq!(file(&dir, "a.txt"), "root\n", "No changes nothing");
            press(&mut app, KeyCode::Char('p'));
        }
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::Stash));
        assert_eq!(file(&dir, "a.txt"), "stash 2\n");
        assert_eq!(status(&app), "Popped stash@{0} to the working tree. U: undo");
        let left = stashes(&dir);
        assert!(left.len() == 1 && left[0].ends_with("idea 1"), "{left:?}");
        let stash = app.stash.as_ref().unwrap();
        assert_eq!(stash.entries.len(), 1, "the list was read again");
        assert!(stash.selected().unwrap().message.ends_with("idea 1"));
        cleanup(&dir);
    }

    /// A pop is recorded: `U` puts the same stash back into the list and
    /// leaves the working tree as the pop made it. Once it is back the
    /// entry cannot be undone a second time.
    #[test]
    fn u_puts_a_popped_stash_back_and_leaves_the_files() {
        let (mut app, dir) = app("stash-pop-undo", 2);
        let popped = app.stash.as_ref().unwrap().selected().unwrap().clone();
        press(&mut app, KeyCode::Char('p'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(stashes(&dir).len(), 1);
        let recorded = app.undo.last().unwrap().action.clone();
        assert_eq!(
            recorded,
            UndoAction::StashPopped {
                hash: popped.hash.clone(),
                message: popped.message.clone(),
            }
        );
        assert!(recorded.title().starts_with("Popped stash "), "{}", recorded.title());

        press(&mut app, KeyCode::Char('U'));
        let Mode::Confirm(action, yes) = app.mode().clone() else {
            panic!("no question: {}", status(&app));
        };
        assert!(yes && !action.is_dangerous());
        let text = action.prompt_lines().join("\n");
        assert!(text.contains("Undo \"Popped stash"), "{text}");
        assert!(text.contains("the working tree stays as it is"), "{text}");
        press(&mut app, KeyCode::Enter);
        assert!(status(&app).starts_with("Undone: Stash"), "{}", status(&app));
        let back = git::list_stashes(&dir).unwrap();
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].hash, popped.hash, "the same stash, as the newest");
        assert_eq!(file(&dir, "a.txt"), "stash 2\n", "the files are not touched");
        assert_eq!(app.undo.len(), 0);
        assert!(recorded.blocked(&dir).unwrap().contains("in the stash list again"));
        cleanup(&dir);
    }

    /// `d` is a DANGER question with No preselected: Enter, n and Esc
    /// drop nothing. Yes drops the selected stash and records it; `U`
    /// asks and puts the same stash back into the list.
    #[test]
    fn d_is_a_danger_question_and_u_puts_the_dropped_stash_back() {
        let (mut app, dir) = app("stash-drop", 2);
        press(&mut app, KeyCode::Char('j'));
        let dropped = app.stash.as_ref().unwrap().selected().unwrap().clone();
        assert!(dropped.message.ends_with("idea 1"));

        press(&mut app, KeyCode::Char('d'));
        let Mode::Confirm(action @ ConfirmAction::StashDrop { .. }, yes) = app.mode().clone() else {
            panic!("no question: {:?}", app.mode());
        };
        assert!(!yes && action.is_dangerous(), "DANGER, No preselected");
        let text = action.prompt_lines().join("\n");
        assert!(text.contains("Drop stash@{1}?") && text.contains("idea 1"), "{text}");
        assert!(text.contains("deleted without being applied"), "{text}");
        for no in [KeyCode::Enter, KeyCode::Char('n'), KeyCode::Esc] {
            press(&mut app, no);
            assert!(matches!(app.mode(), Mode::Stash));
            assert_eq!(stashes(&dir).len(), 2, "{no:?} drops nothing");
            assert_eq!(app.undo.len(), 0);
            press(&mut app, KeyCode::Char('d'));
        }

        press(&mut app, KeyCode::Char('y'));
        let left = stashes(&dir);
        assert!(left.len() == 1 && left[0].ends_with("idea 2"), "{left:?}");
        assert_eq!(file(&dir, "a.txt"), "root\n", "dropped, not applied");
        let said = status(&app).to_string();
        assert_eq!(said, format!("Dropped stash@{{1}} ({}). U: undo", &dropped.hash[..7]));
        assert_eq!(app.stash.as_ref().unwrap().entries.len(), 1);
        assert_eq!(row(&app), Some(0), "the cursor is on a stash that is there");
        let recorded = app.undo.last().unwrap().action.clone();
        assert_eq!(
            recorded,
            UndoAction::StashDropped {
                hash: dropped.hash.clone(),
                message: dropped.message.clone(),
            }
        );

        // U from the stash view: a plain question, then the stash is back
        // and the view shows it without a reload key.
        press(&mut app, KeyCode::Char('U'));
        let Mode::Confirm(action, yes) = app.mode().clone() else {
            panic!("no question: {}", status(&app));
        };
        assert!(yes && !action.is_dangerous());
        let text = action.prompt_lines().join("\n");
        assert!(text.contains("Undo \"Dropped stash") && text.contains("Puts it back"), "{text}");
        press(&mut app, KeyCode::Enter);
        assert!(status(&app).starts_with("Undone: Stash"), "{}", status(&app));
        let back = git::list_stashes(&dir).unwrap();
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].hash, dropped.hash, "the same stash, as the newest");
        assert!(back[0].message.ends_with("idea 1"), "{}", back[0].message);
        assert_eq!(app.stash.as_ref().unwrap().entries.len(), 2);
        assert_eq!(app.undo.len(), 0);
        cleanup(&dir);
    }

    /// A pop that does not apply changes no stash: it stays in the list
    /// and the status line carries git's reason.
    #[test]
    fn a_pop_that_does_not_apply_keeps_the_stash() {
        let (mut app, dir) = app("stash-conflict", 1);
        // The file the stash changes has other uncommitted changes now.
        std::fs::write(dir.join("a.txt"), "in the way\n").unwrap();
        press(&mut app, KeyCode::Char('p'));
        press(&mut app, KeyCode::Char('y'));
        assert!(status(&app).starts_with("Stash error:"), "{}", status(&app));
        assert_eq!(stashes(&dir).len(), 1, "kept");
        assert_eq!(app.stash.as_ref().unwrap().entries.len(), 1);
        assert_eq!(file(&dir, "a.txt"), "in the way\n", "the file is as it was");

        // The same on a committed change that clashes: a conflict, kept.
        run(&dir, &["checkout", "-q", "--", "a.txt"]);
        commit(&dir, "a.txt", "committed meanwhile");
        press(&mut app, KeyCode::Char('p'));
        press(&mut app, KeyCode::Char('y'));
        assert!(status(&app).starts_with("Stash error: CONFLICT"), "{}", status(&app));
        assert_eq!(stashes(&dir).len(), 1, "kept on a conflict");
        cleanup(&dir);
    }

    /// `stash@{n}` is a position: when the list changed outside since it
    /// was read, apply, pop and drop are refused instead of acting on
    /// another stash, and the view shows the list as it is now.
    #[test]
    fn a_list_that_changed_outside_is_not_acted_on() {
        let (mut app, dir) = app("stash-shifted", 1);
        std::fs::write(dir.join("b.txt"), "made in a shell\n").unwrap();
        run(&dir, &["stash", "push", "-q", "-m", "from outside"]);
        assert_eq!(app.stash.as_ref().unwrap().entries.len(), 1, "not seen yet");

        press(&mut app, KeyCode::Char('d'));
        press(&mut app, KeyCode::Char('y'));
        assert!(status(&app).starts_with("Stash error:"), "{}", status(&app));
        assert!(status(&app).contains("reload"), "{}", status(&app));
        assert_eq!(stashes(&dir).len(), 2, "nothing dropped");
        assert_eq!(app.undo.len(), 0, "nothing recorded");
        assert_eq!(app.stash.as_ref().unwrap().entries.len(), 2, "list read again");

        // Stale again: the view believes idea 1 is stash@{0}.
        let stale = git::list_stashes(&dir).unwrap()[1].clone();
        let stale = StashEntry {
            name: "stash@{0}".into(),
            ..stale
        };
        app.execute_stash_apply(stale.clone(), false);
        assert!(status(&app).starts_with("Stash error:"), "{}", status(&app));
        app.execute_stash_apply(stale, true);
        assert_eq!(stashes(&dir).len(), 2, "nothing popped");
        assert!(git::load_status(&dir).unwrap().is_empty(), "nothing applied");
        cleanup(&dir);
    }

    /// `r` reads the list again and keeps the cursor on its row, or on
    /// the last one when the list got shorter.
    #[test]
    fn r_reads_the_list_again() {
        let (mut app, dir) = app("stash-reload", 3);
        press(&mut app, KeyCode::Char('G'));
        run(&dir, &["stash", "drop", "-q", "stash@{0}"]);
        press(&mut app, KeyCode::Char('r'));
        assert_eq!(status(&app), "Stash list reloaded.");
        let stash = app.stash.as_ref().unwrap();
        assert_eq!(stash.entries.len(), 2);
        assert_eq!(row(&app), Some(1), "on the last row that is left");
        assert!(stash.diff_lines.join("\n").contains("+stash 1"));
        run(&dir, &["stash", "clear"]);
        press(&mut app, KeyCode::Char('r'));
        let stash = app.stash.as_ref().unwrap();
        assert!(stash.entries.is_empty() && stash.diff_lines.is_empty());
        assert_eq!(row(&app), None);
        cleanup(&dir);
    }

    /// Esc and Backspace go back to the commit list; `S` opens the view
    /// again; `q` quits.
    #[test]
    fn esc_and_backspace_leave_the_view() {
        let (mut app, dir) = app("stash-leave", 1);
        for leave in [KeyCode::Esc, KeyCode::Backspace] {
            assert!(!press(&mut app, leave));
            assert!(app.stash.is_none() && matches!(app.mode(), Mode::Normal));
            // Nothing of the stash view is left on the line: the commit
            // list has what it said before.
            assert_ne!(app.status_message.as_deref(), Some("No stashes."));
            press(&mut app, KeyCode::Char('S'));
            assert!(app.stash.is_some() && matches!(app.mode(), Mode::Stash));
        }
        assert!(press(&mut app, KeyCode::Char('q')), "q quits");
        assert_eq!(stashes(&dir).len(), 1);
        cleanup(&dir);
    }
}

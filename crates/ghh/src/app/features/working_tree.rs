//! The "Uncommitted changes" row on top of the commit list: what is staged,
//! unstaged and untracked right now. Status is read on a background thread
//! (`repo_watch.rs`);
//! the patch for the diff pane is built when the row is selected.
//!
//! With the setting `staging_untracked: "folders"` (the default) the panes of the row
//! show a folder git knows no file of as one entry, as the staging view
//! does; the counts stay counts of files.

use crate::app::App;
use crate::app::models::{VisibleRow, parse_diff_files};
use crate::git::{self, StageState};

/// Key of the working tree patch in `commit_diff_cache` /
/// `commit_diff_file_cache`, so the diff pane code is the same as for a
/// commit. Not a valid hash, so it cannot clash with one.
pub(crate) const WORKING_TREE_KEY: &str = "working-tree";

/// What row 0 of the commit list knows about the working tree.
#[derive(Default)]
pub struct WorkingTreeState {
    /// Empty = clean working tree, no row.
    pub files: Vec<git::FileStatus>,
    /// Git repositories inside the working tree that are no submodules,
    /// as the last reading found them. Not in `files`: they are no
    /// changes and make no row. The staging screen lists them.
    pub nested_repos: Vec<git::FileStatus>,
    /// Folders git knows no file of, as the last reading found them
    /// (`git::untracked_folders`).
    pub untracked_folders: std::collections::HashSet<String>,
    /// `files` with each of those folders as one row, while the setting
    /// folds them ([`Self::fold`]); `None`: every file is listed.
    pub folded: Option<git::FoldedStatus>,
    /// Patch line where the unstaged / untracked part starts (set when the
    /// patch is loaded).
    pub unstaged_from: usize,
    /// Patch line where the untracked part starts.
    pub untracked_from: usize,
    /// First line shown in the bottom Details pane.
    pub details_scroll: usize,
}

impl WorkingTreeState {
    /// (staged, unstaged, untracked) file counts.
    pub fn counts(&self) -> (usize, usize, usize) {
        let count =
            |state: StageState| self.files.iter().filter(|f| f.stage_state == state).count();
        (
            count(StageState::Staged),
            count(StageState::Unstaged),
            count(StageState::Untracked),
        )
    }

    /// What the Details pane lists: the files, or, folded, the files
    /// with each untracked folder as one row.
    pub fn rows(&self) -> &[git::FileStatus] {
        match &self.folded {
            Some(folded) => &folded.rows,
            None => &self.files,
        }
    }

    /// Untracked files below the folder row `folder`.
    pub fn files_in(&self, folder: &str) -> usize {
        (self.folded.as_ref()).and_then(|folded| folded.files_in.get(folder)).copied().unwrap_or(0)
    }

    /// Fold the untracked folders, or list every file again.
    pub(crate) fn fold(&mut self, on: bool) {
        self.folded = on.then(|| git::fold_untracked(&self.files, &self.untracked_folders, None));
    }

    /// "Uncommitted changes: 2 staged, 3 unstaged, 1 untracked"
    pub fn title(&self) -> String {
        let (staged, unstaged, untracked) = self.counts();
        let parts: Vec<String> = [
            (staged, "staged"),
            (unstaged, "unstaged"),
            (untracked, "untracked"),
        ]
        .iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| format!("{n} {what}"))
        .collect();
        format!("Uncommitted changes: {}", parts.join(", "))
    }

    /// Which part of the patch a line belongs to.
    pub fn section_of(&self, diff_line: usize) -> &'static str {
        if diff_line >= self.untracked_from {
            "untracked"
        } else if diff_line >= self.unstaged_from {
            "unstaged"
        } else {
            "staged"
        }
    }
}

// ── App impl: the row in the list ────────────────

impl App {
    /// New status: add, drop or keep the row, and keep the selection on the
    /// commit it was on (the row sits above every commit).
    pub(crate) fn set_working_tree(&mut self, files: Vec<git::FileStatus>) {
        let was_selected = self.working_tree_selected();
        let had_row = self.working_tree_row_shown();
        self.working_tree.files = files;
        let fold = self.folds_untracked();
        self.working_tree.fold(fold);
        self.working_tree.details_scroll = 0;
        // The cached patch was built from the old file list.
        self.commit_diff_cache.remove(WORKING_TREE_KEY);
        self.commit_diff_file_cache.remove(WORKING_TREE_KEY);
        let selected = self.list_state.selected();
        let offset = self.list_state.offset();
        // The row appears or goes: every commit moves one row, and so do the
        // cursor and the scroll offset, so the screen does not jump.
        match (had_row, self.working_tree_row_wanted()) {
            (false, true) => {
                self.visible.insert(0, VisibleRow::WorkingTree);
                // The only row of an empty list takes the cursor. Not while
                // the history loads: that puts it on the newest commit.
                let alone = self.visible.len() == 1 && !self.history_loading;
                self.list_state.select(selected.map(|row| row + 1).or(alone.then_some(0)));
                // At the very top the new row scrolls into view instead.
                if offset > 0 {
                    *self.list_state.offset_mut() = offset + 1;
                }
            }
            (true, false) => {
                self.visible.remove(0);
                self.list_state.select(
                    selected
                        .filter(|_| !self.visible.is_empty())
                        .map(|row| row.saturating_sub(1)),
                );
                *self.list_state.offset_mut() = offset.saturating_sub(1);
            }
            _ => {}
        }
        if was_selected || self.working_tree_selected() {
            self.schedule_selected_stats_load();
        }
    }

    /// Scroll the bottom Details pane by `delta` lines, stopping when the
    /// last file is on its last line.
    pub(crate) fn scroll_working_tree_details(&mut self, delta: isize) {
        // One summary line, then one line per file; borders take two rows.
        let lines = self.working_tree.rows().len() + 1;
        let shown = self
            .commit_details_region()
            .map_or(1, |rect| usize::from(rect.height.saturating_sub(2)).max(1));
        self.working_tree.details_scroll = self
            .working_tree
            .details_scroll
            .saturating_add_signed(delta)
            .min(lines.saturating_sub(shown));
    }

    /// Top-level list only: a drill view or a filtered list shows commits
    /// of one merge / one search, the working tree is not part of either.
    fn working_tree_row_wanted(&self) -> bool {
        !self.working_tree.files.is_empty()
            && self.drill_stack.is_empty()
            && !self.filter_applies()
    }

    /// Put the row on top of a freshly built `visible` when it belongs
    /// there. Selection is not touched: callers select after building.
    pub(crate) fn ensure_working_tree_row(&mut self) {
        if self.working_tree_row_wanted() && !self.working_tree_row_shown() {
            self.visible.insert(0, VisibleRow::WorkingTree);
        }
    }

    /// Is the row in the list right now? It is always the first row.
    pub(crate) fn working_tree_row_shown(&self) -> bool {
        matches!(self.visible.first(), Some(VisibleRow::WorkingTree))
    }

    /// Is the cursor on the row?
    pub(crate) fn working_tree_selected(&self) -> bool {
        matches!(
            self.list_state.selected().and_then(|i| self.visible.get(i)),
            Some(VisibleRow::WorkingTree)
        )
    }

    /// Number printed in front of a list row: the working tree row is 0,
    /// so commits keep the numbers they have without it.
    pub(crate) fn row_number(&self, row_idx: usize) -> usize {
        row_idx + 1 - usize::from(self.working_tree_row_shown())
    }

    /// Cache key of what the diff pane shows for the selected row.
    pub(crate) fn selected_diff_key(&self) -> Option<&str> {
        if self.working_tree_selected() {
            Some(WORKING_TREE_KEY)
        } else {
            self.selected_commit().map(|commit| commit.hash.as_str())
        }
    }

    // ── App impl: untracked folders, folded or not ────────────────

    /// The setting `staging_untracked` is "folders": the default, so
    /// nothing set folds too.
    pub(crate) fn folds_untracked(&self) -> bool {
        self.settings.resolved.staging_untracked.as_deref() != Some("files")
    }

    /// `\` in staging and on the row: untracked folders as one row
    /// each, or every file. It is the setting, changed as Options does.
    pub(crate) fn toggle_untracked_folders(&mut self) {
        if let Some(setting) = crate::settings_list::find("staging_untracked") {
            let next = if self.folds_untracked() { "files" } else { "folders" };
            self.set_option(setting, next);
        }
    }

    /// The setting changed: the row and the staging view show their
    /// lists the other way. Nothing is read again but the patch of the
    /// row, which has other sections now.
    pub(crate) fn apply_untracked_fold(&mut self) {
        let fold = self.folds_untracked();
        if fold != self.working_tree.folded.is_some() {
            self.working_tree.fold(fold);
            self.working_tree.details_scroll = 0;
            self.commit_diff_cache.remove(WORKING_TREE_KEY);
            self.commit_diff_file_cache.remove(WORKING_TREE_KEY);
            if self.working_tree_selected() {
                self.schedule_selected_stats_load();
            }
        }
        let repo_path = self.repo_path.clone();
        if let Some(staging) = self.staging.as_mut().filter(|staging| staging.fold != fold) {
            let folders = std::mem::take(&mut staging.untracked_folders);
            staging.fold_untracked(&repo_path, fold, folders);
        }
    }

    // ── App impl: the diff of the row ────────────────

    /// Build the patch of the uncommitted changes (staged, then unstaged,
    /// then untracked) for the diff pane, unless it is cached. A git error
    /// becomes the one line shown in the pane.
    pub(crate) fn load_working_tree_diff(&mut self) {
        if self.commit_diff_cache.contains_key(WORKING_TREE_KEY) {
            return;
        }
        let folders = (self.working_tree.folded.is_some()).then_some(&self.working_tree.untracked_folders);
        let lines = match git::working_tree_patch(&self.repo_path, &self.working_tree.files, folders) {
            Ok(patch) => {
                self.working_tree.unstaged_from = patch.unstaged_from;
                self.working_tree.untracked_from = patch.untracked_from;
                patch.lines
            }
            Err(e) => vec![format!("Error loading diff: {e}")],
        };
        self.commit_diff_file_cache
            .insert(WORKING_TREE_KEY.into(), parse_diff_files(&lines));
        self.commit_diff_cache
            .insert(WORKING_TREE_KEY.into(), lines);
    }
}

#[cfg(test)]
mod tests {
    use super::{WORKING_TREE_KEY, WorkingTreeState};
    use crate::app::features::commit_list::testing::{app_with, dirty_files, linear, merge_chain};
    use crate::app::models::VisibleRow;
    use crate::git::{FileStatus, StageState};

    fn file(path: &str, stage_state: StageState) -> FileStatus {
        FileStatus {
            path: path.into(),
            stage_state,
            status_char: 'M',
        }
    }

    /// The title of the row counts the files of each kind and leaves out
    /// the kinds there are none of.
    #[test]
    fn title_counts_the_files_of_each_kind() {
        let mut state = WorkingTreeState::default();
        assert_eq!(state.counts(), (0, 0, 0));
        state.files = vec![
            file("a", StageState::Staged),
            file("b", StageState::Staged),
            file("c", StageState::Untracked),
        ];
        assert_eq!(state.counts(), (2, 0, 1));
        assert_eq!(state.title(), "Uncommitted changes: 2 staged, 1 untracked");
        state.files = vec![file("a", StageState::Unstaged)];
        assert_eq!(state.title(), "Uncommitted changes: 1 unstaged");
        state.files = dirty_files();
        assert_eq!(
            state.title(),
            "Uncommitted changes: 1 staged, 1 unstaged, 1 untracked"
        );
    }

    /// The patch of row 0 is three patches in a row: staged, then not
    /// staged, then untracked files.
    #[test]
    fn patch_line_belongs_to_the_section_it_is_in() {
        let state = WorkingTreeState {
            unstaged_from: 10,
            untracked_from: 25,
            ..Default::default()
        };
        assert_eq!(state.section_of(0), "staged");
        assert_eq!(state.section_of(9), "staged");
        assert_eq!(state.section_of(10), "unstaged");
        assert_eq!(state.section_of(24), "unstaged");
        assert_eq!(state.section_of(25), "untracked");
        assert_eq!(state.section_of(1000), "untracked");
    }

    /// Row 0 is "0": the commits keep the numbers they have without it.
    #[test]
    fn commits_keep_their_numbers_under_the_uncommitted_changes_row() {
        let mut app = app_with(linear(3), "wt-numbers");
        assert_eq!((app.row_number(0), app.row_number(2)), (1, 3));
        app.set_working_tree(dirty_files());
        assert!(app.working_tree_row_shown());
        assert_eq!((app.row_number(0), app.row_number(1), app.row_number(3)), (0, 1, 3));
    }

    /// The diff pane shows the patch of what is selected: of the commit, or
    /// of the uncommitted changes; nothing for a row that is neither.
    #[test]
    fn diff_key_follows_the_selected_row() {
        let mut app = app_with(merge_chain(), "wt-diff-key");
        app.set_working_tree(dirty_files());
        app.collapsed_merges.insert("hash1".into());
        app.rebuild_visible();
        app.list_state.select(Some(0));
        assert!(app.working_tree_selected());
        assert_eq!(app.selected_diff_key(), Some(WORKING_TREE_KEY));
        app.list_state.select(Some(1));
        assert!(!app.working_tree_selected());
        assert_eq!(app.selected_diff_key(), Some("hash0"));
        app.list_state.select(Some(3));
        assert!(matches!(app.visible[3], VisibleRow::CollapsedBranch { .. }));
        assert_eq!(app.selected_diff_key(), None);
    }

    /// Changes appear while the list is scrolled: the same commits stay on
    /// the screen, the same one selected.
    #[test]
    fn row_appearing_keeps_a_scrolled_list_where_it_is() {
        let mut app = app_with(linear(50), "wt-scrolled");
        app.list_state.select(Some(30));
        *app.list_state.offset_mut() = 20;
        app.set_working_tree(dirty_files());
        assert_eq!(app.selected_commit_index(), Some(30));
        assert_eq!(app.list_state.offset(), 21, "one row more above");
        app.set_working_tree(Vec::new());
        assert_eq!(app.selected_commit_index(), Some(30));
        assert_eq!(app.list_state.offset(), 20);
        // At the top the row comes into view: the list is not pushed down.
        *app.list_state.offset_mut() = 0;
        app.set_working_tree(dirty_files());
        assert_eq!(app.list_state.offset(), 0);
    }

    /// The row goes while it is selected (everything was committed): the
    /// cursor is on the newest commit, and its details are asked for.
    #[test]
    fn row_going_while_selected_leaves_the_cursor_on_the_first_commit() {
        let mut app = app_with(linear(3), "wt-row-goes");
        app.set_working_tree(dirty_files());
        app.list_state.select(Some(0));
        app.selected_stats_due_at = None;
        app.set_working_tree(Vec::new());
        assert!(!app.working_tree_row_shown());
        assert_eq!(app.selected_commit_index(), Some(0));
        assert!(app.selected_stats_due_at.is_some());
    }

    /// A new reading drops the patch that was built from the old one and
    /// starts the Details pane at its top.
    #[test]
    fn new_status_drops_the_old_patch() {
        let mut app = app_with(linear(3), "wt-new-status");
        app.set_working_tree(dirty_files());
        app.commit_diff_cache
            .insert(WORKING_TREE_KEY.into(), vec!["old patch".into()]);
        app.commit_diff_file_cache
            .insert(WORKING_TREE_KEY.into(), Vec::new());
        app.working_tree.details_scroll = 2;
        let mut files = dirty_files();
        files.push(file("d.rs", StageState::Unstaged));
        app.set_working_tree(files);
        assert!(!app.commit_diff_cache.contains_key(WORKING_TREE_KEY));
        assert!(!app.commit_diff_file_cache.contains_key(WORKING_TREE_KEY));
        assert_eq!(app.working_tree.details_scroll, 0);
        assert_eq!(app.working_tree.files.len(), 4);
        assert_eq!(app.visible.len(), 4, "still one row for them");
    }

    /// A list filtered to the search matches is a list of matches: the
    /// uncommitted changes are not one. Filter off: the row is back.
    #[test]
    fn row_is_left_out_of_a_filtered_list() {
        let mut app = app_with(linear(5), "wt-filtered");
        app.set_working_tree(dirty_files());
        app.search.matches = vec![1, 3];
        app.toggle_search_filter();
        assert!(app.search.filter_active);
        assert!(!app.working_tree_row_shown());
        assert_eq!(app.visible.len(), 2);
        assert_eq!(app.row_number(0), 1);
        app.toggle_search_filter();
        assert!(app.working_tree_row_shown());
        assert_eq!(app.visible.len(), 6);
    }

    /// The Details pane of row 0 scrolls until its last file is on its
    /// last row, and not at all when everything fits.
    #[test]
    fn details_scroll_stops_at_the_last_file() {
        use crate::app::features::commit_list::testing::set_screen;
        let mut app = app_with(linear(3), "wt-details-scroll");
        set_screen(100, 30);
        app.set_working_tree(dirty_files());
        app.scroll_working_tree_details(5);
        assert_eq!(app.working_tree.details_scroll, 0, "4 lines in 6 rows");
        let many = (0..20)
            .map(|i| file(&format!("f{i}"), StageState::Unstaged))
            .collect();
        app.set_working_tree(many);
        app.scroll_working_tree_details(4);
        assert_eq!(app.working_tree.details_scroll, 4);
        app.scroll_working_tree_details(isize::MAX);
        assert_eq!(app.working_tree.details_scroll, 21 - 6);
        app.scroll_working_tree_details(isize::MIN);
        assert_eq!(app.working_tree.details_scroll, 0);
    }

    /// The patch of row 0 from a repository: a staged, a changed and an
    /// untracked file, each in its section, each a file of the Files column.
    #[test]
    fn patch_of_the_uncommitted_changes_has_three_sections() {
        use crate::git::refs::testing::{repo, run};
        let dir = repo("wt-patch");
        std::fs::write(dir.join("a.txt"), "root\nstaged line\n").unwrap();
        run(&dir, &["add", "a.txt"]);
        std::fs::write(dir.join("b.txt"), "main two\nunstaged line\n").unwrap();
        std::fs::write(dir.join("new.txt"), "untracked line\n").unwrap();

        let mut app = crate::app::App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        let commits = crate::git::load_commits(&dir, app.commit_sort).unwrap();
        app.replace_commits(commits);
        app.set_working_tree(crate::git::load_status(&dir).unwrap());
        assert_eq!(app.working_tree.counts(), (1, 1, 1));
        app.list_state.select(Some(0));
        // Closed, then opened: opening is what reads the patch.
        app.show_commit_diff = false;
        app.toggle_commit_diff();

        let lines = app.commit_diff_cache[WORKING_TREE_KEY].clone();
        let at = |needle: &str| {
            lines
                .iter()
                .position(|line| line == needle)
                .unwrap_or_else(|| panic!("{needle:?} not in the patch: {lines:#?}"))
        };
        let (staged, unstaged, untracked) = (
            at("+staged line"),
            at("+unstaged line"),
            at("+untracked line"),
        );
        assert!(staged < unstaged && unstaged < untracked);
        assert_eq!(app.working_tree.section_of(staged), "staged");
        assert_eq!(app.working_tree.section_of(unstaged), "unstaged");
        assert_eq!(app.working_tree.section_of(untracked), "untracked");

        let files = app.commit_diff_file_cache[WORKING_TREE_KEY].clone();
        let listed: Vec<(&str, &str)> = files
            .iter()
            .map(|file| {
                (
                    file.path.as_str(),
                    app.working_tree.section_of(file.diff_line),
                )
            })
            .collect();
        assert_eq!(
            listed,
            [
                ("a.txt", "staged"),
                ("b.txt", "unstaged"),
                ("new.txt", "untracked")
            ]
        );
        assert_eq!(app.files_rows(), 4, "All files and the three");

        // One file picked: only its lines, without the heading of the
        // section that follows.
        app.select_files_row(1);
        let shown = app.shown_diff_lines().unwrap();
        assert!(shown.iter().any(|line| line == "+staged line"));
        assert!(!shown.iter().any(|line| line == "+unstaged line"));
        assert!(!shown.last().unwrap().starts_with('\u{2500}'));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The row folds the untracked folders in its panes when nothing is
    /// set: one line in Details, one section of the patch, one row of
    /// the Files column. The title still counts files. `\` lists every
    /// file, and folds again.
    #[test]
    fn the_row_folds_untracked_folders_until_backslash_lists_every_file() {
        use crate::git::refs::testing::repo;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let dir = repo("row0-fold");
        std::fs::create_dir_all(dir.join("new/sub")).unwrap();
        for file in ["new/a.txt", "new/sub/c.txt", "loose.txt"] {
            std::fs::write(dir.join(file), format!("{file}\n")).unwrap();
        }
        let mut app = crate::app::App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        app.apply_repo_snapshot(crate::git::repo_snapshot(&dir).unwrap());
        app.list_state.select(Some(0));
        assert!(app.working_tree_selected());
        let rows = |app: &crate::app::App| -> Vec<String> {
            app.working_tree.rows().iter().map(|file| file.path.clone()).collect()
        };
        let sections = |app: &mut crate::app::App| -> Vec<String> {
            app.load_working_tree_diff();
            app.commit_diff_file_cache[WORKING_TREE_KEY].iter().map(|file| file.path.clone()).collect()
        };
        assert_eq!(rows(&app), ["loose.txt", "new/"], "folded from the start");
        assert_eq!(sections(&mut app), ["loose.txt", "new/"]);

        app.process_key(KeyEvent::new(KeyCode::Char('\\'), KeyModifiers::NONE));
        assert_eq!(rows(&app), ["loose.txt", "new/a.txt", "new/sub/c.txt"]);
        assert_eq!(sections(&mut app), ["loose.txt", "new/a.txt", "new/sub/c.txt"], "the patch is built again");

        app.process_key(KeyEvent::new(KeyCode::Char('\\'), KeyModifiers::NONE));
        assert_eq!(rows(&app), ["loose.txt", "new/"]);
        assert_eq!(app.working_tree.files_in("new/"), 2);
        assert_eq!(app.working_tree.title(), "Uncommitted changes: 3 untracked", "files are counted");
        assert_eq!(sections(&mut app), ["loose.txt", "new/"], "the patch is built again");
        let patch = &app.commit_diff_cache[WORKING_TREE_KEY];
        assert!(patch.iter().any(|line| line == "Untracked folder new/: 2 files"), "{patch:?}");
        let untracked = patch.iter().position(|line| line == "diff --git a/new/ b/new/").unwrap();
        assert_eq!(app.working_tree.section_of(untracked), "untracked");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Started with no commit and no file, then a file appears: the row
    /// is the only one and it is selected, so the panes are about it.
    /// Gone and back again: the same.
    #[test]
    fn row_appearing_in_an_empty_list_is_selected() {
        let mut app = app_with(Vec::new(), "wt-empty-list");
        assert_eq!(app.list_state.selected(), None);
        for _ in 0..2 {
            app.selected_stats_due_at = None;
            app.set_working_tree(dirty_files());
            assert!(app.working_tree_selected());
            assert!(app.selected_stats_due_at.is_some(), "its patch is asked for");
            app.set_working_tree(Vec::new());
            assert_eq!(app.list_state.selected(), None);
        }
    }

    /// While the history is still being read the row does not take the
    /// cursor: it goes to the newest commit when that arrives.
    #[test]
    fn row_appearing_before_the_history_leaves_the_cursor_to_the_first_commit() {
        let mut app = app_with(Vec::new(), "wt-before-history");
        app.history_loading = true;
        app.set_working_tree(dirty_files());
        app.apply_progressive_commits(linear(3), "test.apply");
        assert_eq!(app.selected_commit_index(), Some(0));
    }
}

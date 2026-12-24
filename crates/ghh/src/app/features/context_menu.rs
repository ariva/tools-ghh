//! Right-click / `.` context menu: building actions, executing them and
//! copying commit data to the clipboard.

use crate::app::App;
use crate::app::features::search::SearchField;
use crate::app::models::{
    CommitDiffFile, CommitListFocus, ContextMenuAction, ContextMenuState, Mode, parse_diff_files,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use crate::git;

/// The file a menu was opened on, for its entries about a file.
#[derive(Debug, Clone, PartialEq)]
pub struct MenuFile {
    /// From the root of the repository, as git names it.
    pub path: String,
    /// The line of the file the menu was opened on, in a diff pane.
    pub line: Option<usize>,
    /// Staging: the row of the file in the status list. Its diff is read
    /// from git, also when the pane shows the diff of another row.
    pub staging_row: Option<usize>,
}

/// The lines of a diff as text to copy. The rows of a picture (cells of
/// colour for the pane, `git::binary::PICTURE_ROW`) are no text: left out.
fn diff_text<S: AsRef<str>>(lines: impl Iterator<Item = S>) -> (String, usize) {
    let kept: Vec<S> = lines.filter(|line| !line.as_ref().starts_with(git::binary::PICTURE_ROW)).collect();
    (kept.iter().map(AsRef::as_ref).collect::<Vec<_>>().join("\n"), kept.len())
}

/// The file in the working tree, when it is there: `root` + `path`.
fn file_on_disk(root: Option<&std::path::Path>, path: &str) -> Option<std::path::PathBuf> {
    Some(root?.join(path)).filter(|file| file.is_file())
}

/// What a copy entry of a file menu puts on the clipboard. `None`: the
/// entry copies nothing, or what it needs is not known.
fn file_copy_text(
    action: ContextMenuAction,
    root: Option<&std::path::Path>,
    path: &str,
    line: Option<usize>,
) -> Option<String> {
    match action {
        ContextMenuAction::CopyFilePath => Some(path.to_string()),
        ContextMenuAction::CopyFileFullPath => {
            // By its parts: git names a path with `/` on every system.
            Some(root?.join(path).components().collect::<std::path::PathBuf>().display().to_string())
        },
        ContextMenuAction::CopyFileName => path.rsplit('/').next().map(str::to_string),
        ContextMenuAction::CopyFilePathLine => Some(format!("{path}:{}", line?)),
        _ => None,
    }
}

// ── App impl: opening the menu ────────────────

impl App {
    /// Does a right click at this cell get the commit's copy menu? Yes
    /// inside the diff panes (info, patch) and the Details pane, while a
    /// commit is selected. Only in the commit list: the rects are those of
    /// its layout, and in another view other panes lie there.
    pub(crate) fn is_commit_context_position(&self, column: u16, row: u16) -> bool {
        matches!(self.mode(), Mode::Normal)
            && self.selected_commit().is_some()
            && (self.commit_diff_regions().is_some_and(|(info, diff)| {
                Self::rect_contains(info, column, row) || Self::rect_contains(diff, column, row)
            }) || self
                .commit_details_region()
                .is_some_and(|details| Self::rect_contains(details, column, row)))
    }

    /// Open the menu at cell (`x`, `y`) with these entries. "Copy selection"
    /// is put first while text is selected with the mouse. No entries, no menu.
    pub(crate) fn open_context_menu(
        &mut self,
        x: u16,
        y: u16,
        mut actions: Vec<ContextMenuAction>,
    ) {
        if self
            .text_selection
            .as_ref()
            .is_some_and(|selection| !selection.text.trim().is_empty())
        {
            actions.insert(0, ContextMenuAction::CopySelection);
        }
        if actions.is_empty() {
            return;
        }
        self.context_menu = Some(ContextMenuState {
            x,
            y,
            actions,
            selected: 0,
            // Asked once, when the menu opens: the Paste entry depends on it.
            clipboard_available: Self::read_clipboard_text().is_some(),
        });
    }

    /// The menu of a Details pane at cell (`x`, `y`): "Copy details"
    /// when the pane says something ("Copy selection" is put first by
    /// `open_context_menu` while text is selected).
    pub(crate) fn open_details_menu(&mut self, x: u16, y: u16) {
        let actions = match crate::ui::screens::details_text(self) {
            Some(_) => vec![ContextMenuAction::CopyDetails],
            None => Vec::new(),
        };
        self.open_context_menu(x, y, actions);
    }

    /// "Copy details": the text of the Details pane of the view on
    /// screen, whole, also the lines the pane has no room for.
    fn copy_details(&mut self) {
        let Some(text) = crate::ui::screens::details_text(self) else {
            return;
        };
        self.copy_text(&text, "the details");
    }

    /// "Copy all diff changes", when the view on screen has a diff read: for the
    /// menus of the lists and of the panes of a diff.
    pub(crate) fn copy_diff_entry(&self) -> Option<ContextMenuAction> {
        self.diff_whole_lines().map(|_| ContextMenuAction::CopyDiff)
    }

    /// The lines of `path` in the diff of the view on screen, and how many
    /// files that diff has. `None`: no diff, or the file is not in it (in
    /// staging: another file than the one whose diff is shown).
    fn file_diff_lines(&self, path: &str) -> Option<(&[String], usize)> {
        let lines = self.diff_whole_lines()?;
        let files = parse_diff_files(lines);
        let at = files.iter().position(|file| file.path == path)?;
        let range = crate::app::features::diff_files::file_range(lines, &files, Some(at));
        Some((&lines[range], files.len()))
    }

    /// "Copy all diff changes": the whole diff, not folded to the matches of a search.
    fn copy_diff(&mut self) {
        let Some(lines) = self.diff_whole_lines() else {
            self.status_message = Some("No diff to copy.".into());
            return;
        };
        let files = parse_diff_files(lines).len();
        let (text, count) = diff_text(lines.iter());
        let what = match files {
            1 => format!("the diff: 1 file, {count} lines"),
            files => format!("the diff: {files} files, {count} lines"),
        };
        self.copy_text(&text, &what);
    }

    /// "Copy diff of this file": the part of the file the menu was opened on.
    fn copy_file_diff(&mut self) {
        let Some(MenuFile { path, staging_row, .. }) = self.menu_file.take() else {
            return;
        };
        // Staging: the row's own diff, as its pane would show it.
        let row = staging_row.and_then(|row| self.staging.as_ref()?.files.get(row));
        let (text, count) = match row {
            Some(file) => match git::get_file_diff(&self.repo_path, file) {
                Ok(diff) => diff_text(diff.lines()),
                Err(error) => {
                    self.status_message = Some(format!("Not copied: {error}"));
                    return;
                }
            },
            None => match self.file_diff_lines(&path) {
                Some((lines, _)) => diff_text(lines.iter()),
                None => {
                    self.status_message = Some(format!("No diff of {path} to copy."));
                    return;
                }
            },
        };
        self.copy_text(&text, &format!("the diff of {path}: {count} lines"));
    }

    /// Staging: every staged change, or every one that is not, as git
    /// prints them.
    fn copy_changes(&mut self, staged: bool) {
        let which = if staged { "staged" } else { "unstaged" };
        match git::changes_patch(&self.repo_path, staged) {
            Ok(patch) if patch.trim().is_empty() => {
                self.status_message = Some(format!("No {which} changes to copy."))
            }
            Ok(patch) => {
                let what = format!("all {which} changes: {} lines", patch.lines().count());
                self.copy_text(&patch, &what);
            }
            Err(error) => self.status_message = Some(format!("Not copied: {error}")),
        }
    }

    /// Put `text` on the clipboard and say so: "Copied `what`."
    pub(crate) fn copy_text(&mut self, text: &str, what: &str) {
        self.status_message = Some(match self.write_clipboard_text(text) {
            true => format!("Copied {what}."),
            false => "Clipboard copy unavailable.".into(),
        });
    }

    /// The copy entries about one commit: what the diff and Details panes offer.
    pub(crate) fn commit_copy_context_actions() -> Vec<ContextMenuAction> {
        vec![
            ContextMenuAction::CopyHash,
            ContextMenuAction::CopyAuthor,
            ContextMenuAction::CopyCommitMessage,
            ContextMenuAction::CopyChangedFiles,
            ContextMenuAction::CopyAllInfo,
            ContextMenuAction::CopyDiffPatch,
        ]
    }

    /// The search block of a diff pane's menu: open the bar, and for a
    /// search that is kept what `n`, `N`, `z` and `Z` do.
    pub(crate) fn diff_search_actions(&self) -> Vec<ContextMenuAction> {
        let find = &self.diff_look.find;
        let mut actions = vec![ContextMenuAction::FindInDiff, ContextMenuAction::GoToLine];
        if !find.text.is_empty() {
            actions.extend([
                ContextMenuAction::DiffFindNext,
                ContextMenuAction::DiffFindPrevious,
                match find.fold {
                    Some(_) => ContextMenuAction::DiffFindAll,
                    None => ContextMenuAction::DiffFindOnly,
                },
                ContextMenuAction::DiffFindDrop,
            ]);
        }
        actions
    }

    /// The search block of a files pane's menu, as for the diff.
    fn file_search_actions(&self) -> Vec<ContextMenuAction> {
        let find = &self.diff_look.file_find;
        let mut actions = vec![ContextMenuAction::FindFile];
        if !find.text.is_empty() {
            actions.extend([
                ContextMenuAction::FileFindNext,
                ContextMenuAction::FileFindPrevious,
                if find.only { ContextMenuAction::FileFindAll } else { ContextMenuAction::FileFindOnly },
                ContextMenuAction::FileFindDrop,
            ]);
        }
        actions
    }

    /// The search block of the commit list's menu.
    fn commit_search_actions(&self) -> Vec<ContextMenuAction> {
        let mut actions = vec![ContextMenuAction::SearchCommits, ContextMenuAction::GoTo];
        if !self.search.matches.is_empty() || self.search.filter_active {
            actions.extend([
                ContextMenuAction::SearchNext,
                ContextMenuAction::SearchPrevious,
                if self.search.filter_active { ContextMenuAction::SearchAll } else { ContextMenuAction::SearchOnly },
                ContextMenuAction::SearchDrop,
            ]);
        }
        actions
    }

    /// Open the menu of the files pane at cell (`x`, `y`), for the file
    /// of `row` of the pane: what can be done with that file, then the
    /// search of the pane. "All files" and no row: the search only. An
    /// entry that cannot do anything here is left out.
    pub(crate) fn open_file_menu(&mut self, x: u16, y: u16, row: Option<usize>) {
        let Some(pane) = self.files_pane() else {
            return;
        };
        let file = row.and_then(|row| pane.file_of(row));
        // Staging: the row of an untracked folder, and the folder the
        // list stands in.
        let staging = self.staging.as_ref().filter(|_| matches!(self.mode(), Mode::Staging));
        let folder_row = staging.zip(file).and_then(|(staging, file)| staging.files.get(file)).is_some_and(|file| {
            file.stage_state == git::StageState::UntrackedDir
        });
        // What `x` throws away: unstaged changes, not those of a conflict.
        let discardable = staging.zip(file).and_then(|(staging, file)| staging.files.get(file)).is_some_and(|file| {
            file.stage_state == git::StageState::Unstaged && file.status_char != 'U'
        });
        let in_conflict = (staging.zip(file).and_then(|(staging, file)| staging.files.get(file)))
            .is_some_and(|file| file.in_conflict());
        // What `d` deletes: an untracked file or folder.
        let deletable = staging.zip(file).and_then(|(staging, file)| staging.files.get(file)).is_some_and(|file| {
            matches!(file.stage_state, git::StageState::Untracked | git::StageState::UntrackedDir)
        });
        // What the stash popup can take alone: not a nested repository.
        let stashable = staging.zip(file).and_then(|(staging, file)| staging.files.get(file)).is_some_and(|file| {
            file.stage_state != git::StageState::NestedRepo
        });
        let inside = staging.is_some_and(|staging| staging.folder().is_some());
        let mut actions = Vec::new();
        if let Some(file) = file {
            let path = pane.paths[file].clone();
            let root = self.files_root();
            actions.push(ContextMenuAction::CopyFilePath);
            if root.is_some() {
                actions.push(ContextMenuAction::CopyFileFullPath);
            }
            // A folder (`dir/`) has no name of a file and no history of
            // its own.
            if !path.ends_with('/') {
                actions.push(ContextMenuAction::CopyFileName);
                // The history searched is the one of the open repository:
                // not offered for a file of another one.
                if !matches!(self.mode(), Mode::Repos) {
                    actions.push(ContextMenuAction::FindFileInHistory);
                }
            }
            if folder_row {
                actions.push(ContextMenuAction::OpenFolder);
            }
            if in_conflict {
                actions.push(ContextMenuAction::ResolveConflict);
            }
            if matches!(self.mode(), Mode::Staging) {
                actions.push(ContextMenuAction::StageFile);
                if discardable {
                    actions.push(ContextMenuAction::DiscardFile);
                }
                if deletable {
                    actions.push(ContextMenuAction::DeleteFile);
                }
                if stashable {
                    actions.push(ContextMenuAction::StashFile);
                }
            } else if pane.all_row {
                // The file that is shown alone: back to all of them.
                let alone = pane.file_of(pane.row) == Some(file);
                actions.push(if alone { ContextMenuAction::ShowAllFiles } else { ContextMenuAction::ShowOnlyFile });
            }
            if file_on_disk(root.as_deref(), &path).is_some() {
                actions.push(ContextMenuAction::OpenInEditor);
            }
            // The file's part of the diff that is read; in staging the
            // diff of the row, read from git when it is chosen (not of a
            // folder or a nested repository: they have none).
            // After the other copies of the file.
            let staging_file = staging.is_some() && !folder_row && stashable;
            if staging_file || self.file_diff_lines(&path).is_some() {
                let copies = [
                    ContextMenuAction::CopyFilePath,
                    ContextMenuAction::CopyFileFullPath,
                    ContextMenuAction::CopyFileName,
                ];
                let at = actions.iter().filter(|action| copies.contains(action)).count();
                actions.insert(at, ContextMenuAction::CopyFileDiff);
            }
            self.menu_file = Some(MenuFile { path, line: None, staging_row: staging_file.then_some(file) });
        } else {
            self.menu_file = None;
        }
        // The whole diff; in staging the diff is one file's, which the
        // entry above copies, and all the changes come from git.
        if staging.is_some() {
            actions.extend([ContextMenuAction::CopyStagedDiff, ContextMenuAction::CopyUnstagedDiff]);
        } else {
            actions.extend(self.copy_diff_entry());
        }
        // The way back up, for the pointer: on every row and under them.
        if inside {
            actions.push(ContextMenuAction::FolderUp);
        }
        actions.extend(self.file_search_actions());
        self.open_context_menu(x, y, actions);
    }

    /// `.` in a files pane: the menu of the file picked, at the top left
    /// corner of the pane.
    pub(crate) fn open_file_menu_for_pick(&mut self) {
        if let Some(pane) = self.files_pane() {
            self.open_file_menu(pane.rect.x.saturating_add(1), pane.rect.y.saturating_add(1), Some(pane.row));
        }
    }

    /// Open the menu of the diff pane on screen at cell (`x`, `y`): its
    /// search, "copy path:line" for the diff line `row` rows under the
    /// first one shown, where that line comes from, and in the commit list
    /// the copy entries of the commit. `marked`: the menu is about this
    /// line of the whole diff, not about the row.
    pub(crate) fn open_diff_menu(&mut self, x: u16, y: u16, row: usize, marked: Option<usize>) {
        let mut actions = self.hunk_menu_entries();
        actions.extend(self.diff_search_actions());
        let line = marked
            .and_then(|line| line.checked_sub(self.shown_diff_range()?.start))
            .or_else(|| self.diff_line_at_row(row));
        self.menu_file = line.and_then(|line| self.diff_menu_file(line));
        self.menu_line = line.and_then(|line| self.origin_line_at(line));
        if self.menu_file.as_ref().is_some_and(|file| file.line.is_some()) {
            actions.push(ContextMenuAction::CopyFilePathLine);
        }
        // One file of several: its part of the diff.
        let path = self.menu_file.as_ref().map(|file| file.path.clone());
        if path.is_some_and(|path| self.file_diff_lines(&path).is_some_and(|(_, files)| files > 1)) {
            actions.push(ContextMenuAction::CopyFileDiff);
        }
        if matches!(self.mode(), Mode::Normal) && self.selected_commit().is_some() {
            actions.extend(Self::commit_copy_context_actions());
        } else {
            // The commit list has "Copy diff/patch" among those.
            actions.extend(self.copy_diff_entry());
        }
        if self.menu_line.is_some() {
            actions.push(ContextMenuAction::ShowLineOrigin);
        }
        actions.push(match self.settings.resolved.diff_changed_words {
            Some(false) => ContextMenuAction::MarkDiffWords,
            _ => ContextMenuAction::HideDiffWords,
        });
        self.open_context_menu(x, y, actions);
    }

    /// The line of the diff on screen drawn `row` rows under the top of
    /// its pane, the last one when the text ends above. Counted in the
    /// text that is not folded.
    fn diff_line_at_row(&mut self, row: usize) -> Option<usize> {
        let scroll = *self.diff_on_screen_scroll()?;
        let pane = self.diff_pane_rect()?;
        let lines = self.diff_on_screen_lines()?;
        let find = &self.diff_look.find;
        let drawn = find.folded(lines).map_or(lines, |fold| &fold.lines[..]);
        let last = drawn.len().checked_sub(1)?;
        let line = crate::ui::screens::diff::line_at(drawn, scroll, pane, &self.diff_look, row as u16).unwrap_or(last);
        Some(find.origin_line(line).min(lines.len().checked_sub(1)?))
    }

    /// The file, and the line in it, of the line `at` of the diff on
    /// screen. No line on a header.
    fn diff_menu_file(&self, at: usize) -> Option<MenuFile> {
        let lines = self.diff_on_screen_lines()?;
        let path = match parse_diff_files(&lines[..=at]).pop() {
            Some(file) => file.path,
            // A diff of one file without its header: the file picked.
            None => {
                let pane = self.files_pane()?;
                pane.paths.get(pane.file_of(pane.row)?)?.clone()
            }
        };
        let numbers = crate::ui::screens::diff::line_numbers(lines, at, at + 1);
        let line = numbers.first().and_then(|(old, new)| new.or(*old));
        Some(MenuFile { path, line, staging_row: None })
    }

    /// The full menu of a commit in the list: the copy entries, the jumps,
    /// then the search of the list and what changes the repository.
    /// While something is marked to compare: only what is about the mark.
    pub(crate) fn commit_list_context_actions(&self) -> Vec<ContextMenuAction> {
        if self.compare_mark.is_some() {
            return self.compare_actions();
        }
        let mut actions = Self::commit_copy_context_actions();
        actions.push(ContextMenuAction::GotoMergeCommit);
        actions.push(ContextMenuAction::DrillIntoMerge);
        actions.push(if self.show_commit_diff {
            ContextMenuAction::HideDetails
        } else {
            ContextMenuAction::ViewDetails
        });
        actions.push(ContextMenuAction::ShowRefsHere);
        actions.extend(self.web_entries());
        actions.push(ContextMenuAction::NewBranchHere);
        actions.push(ContextMenuAction::NewTagHere);
        actions.push(ContextMenuAction::PushUpToHere);
        actions.push(ContextMenuAction::Pull);
        // A new commit on top: under "apply", above the fence.
        actions.push(ContextMenuAction::RevertCommit);
        actions.extend(self.compare_actions());
        actions.extend(self.commit_search_actions());
        // Destructive entries go last; the renderer fences them off.
        actions.push(ContextMenuAction::EditCommit);
        actions.push(ContextMenuAction::SquashFromHere);
        // Only with something to put there.
        if self.working_tree.counts().0 > 0 {
            actions.push(ContextMenuAction::PutStagedInto);
        }
        // Not offered when the setting `delete_commit` switches it off.
        if self.settings.resolved.delete_commit != Some(false) {
            actions.push(ContextMenuAction::DeleteCommit);
        }
        actions.push(ContextMenuAction::ResetSoftHere);
        actions
    }

    /// `.`: open the menu of the focused pane at its top left corner. The
    /// list gets the full menu, the diff info pane the copy entries, the
    /// patch pane its search too, the Files column the menu of the file
    /// picked; the Details pane has none (it has the keys only on the row
    /// of the uncommitted changes, which is no commit).
    pub(crate) fn open_context_menu_for_active_pane(&mut self) {
        if self.show_commit_diff && self.commit_list_focus == CommitListFocus::Files {
            return self.open_file_menu_for_pick();
        }
        let Some(hash) = self.selected_commit().map(|commit| commit.hash.clone()) else {
            self.status_message = Some("No commit selected.".into());
            return;
        };
        // The menu names the pull request of the merge.
        if let Some(at) = self.commit_position(&hash) {
            self.merge_point_of(at);
        }

        let pane_and_actions = match self.commit_list_focus {
            CommitListFocus::List => self
                .commit_list_regions()
                .map(|(list, _)| (list, self.commit_list_context_actions())),
            // The patch can be searched; the info above it not.
            CommitListFocus::Diff if self.show_commit_diff => {
                if let Some((_, diff)) = self.commit_diff_regions() {
                    let marked = self.marked_line();
                    self.open_diff_menu(diff.x.saturating_add(1), diff.y.saturating_add(1), 0, marked);
                }
                return;
            }
            CommitListFocus::DiffInfo if self.show_commit_diff => {
                self.commit_diff_regions().map(|(info, _)| (info, Self::commit_copy_context_actions()))
            }
            CommitListFocus::DiffInfo
            | CommitListFocus::Files
            | CommitListFocus::Diff
            | CommitListFocus::Details => None,
        };

        if let Some((pane, actions)) = pane_and_actions {
            self.open_context_menu(pane.x.saturating_add(1), pane.y.saturating_add(1), actions);
        }
    }

    /// The menu of the commit under the cursor of the commits pane
    /// (branches and tags views), at cell (`x`, `y`).
    pub(crate) fn open_pane_commit_menu(&mut self, x: u16, y: u16) {
        if self.pane_commit().is_none() {
            self.status_message = Some("No commit selected.".into());
            return;
        }
        // Something is marked to compare: only what is about the mark.
        if self.on_compare_mark().is_some() {
            return self.open_context_menu(x, y, self.compare_actions());
        }
        // Three sections: copy, cherry-pick, the filter of the pane.
        let mut actions = vec![
            ContextMenuAction::PaneCommitCopyHash,
            ContextMenuAction::PaneCommitCopySubject,
        ];
        actions.extend(self.copy_diff_entry());
        // A commit of another repository (Repositories view) is not
        // picked into this one, nor compared with one of it.
        match self.mode() {
            Mode::Repos => {}
            Mode::Compare => actions.extend(self.compare_view_actions()),
            _ => {
                actions.extend(self.web_entries());
                actions.push(ContextMenuAction::PickCommit);
                actions.extend(self.compare_actions());
            }
        }
        actions.push(ContextMenuAction::PaneCommitFilter);
        self.open_context_menu(x, y, actions);
    }

    /// The working tree the files of the pane on screen are in: of the
    /// open repository, or of the one under the cursor of the
    /// Repositories view. `None`: a bare repository.
    fn files_root(&self) -> Option<std::path::PathBuf> {
        match (self.mode(), self.repos.as_ref().and_then(|view| view.selected())) {
            (Mode::Repos, Some(row)) => git::worktree_root(std::path::Path::new(&row.path)),
            _ => git::worktree_root(&self.repo_path),
        }
    }

    /// The commit under the cursor of the commits pane: of the branches
    /// and tags views, or of the Repositories view.
    pub(crate) fn pane_commit(&self) -> Option<&crate::git::RefLogLine> {
        let pane = self.side_refs()?;
        pane.preview.get(pane.side.selected)
    }

    /// Copy the full hash, or the subject, of that commit.
    fn copy_pane_commit(&mut self, hash: bool) {
        let Some(commit) = self.pane_commit() else {
            return;
        };
        let text = if hash { commit.hash.clone() } else { commit.subject.clone() };
        self.status_message = Some(match self.write_clipboard_text(&text) {
            true => format!("Copied: {text}"),
            false => "Clipboard copy unavailable.".into(),
        });
    }

    // ── App impl: running an entry ────────────────

    /// Run the selected entry. The menu is closed first, whatever the entry.
    pub(crate) fn execute_context_menu_action(&mut self) {
        let Some(menu) = self.context_menu.take() else {
            return;
        };
        let Some(action) = menu.actions.get(menu.selected).copied() else {
            return;
        };
        self.log_menu_entry(action);
        match action {
            // Text selected with the mouse in a pane, or else what is
            // selected where text is typed (as Ctrl+C there).
            ContextMenuAction::CopySelection => match self.typed_selection() {
                Some(text) if self.text_selection.is_none() => self.report_copy(&text, false),
                _ => self.copy_selected_text(),
            },
            ContextMenuAction::CopyWholeText => {
                if let Some(text) = self.typed_editor().map(|editor| editor.text()) {
                    self.report_copy(&text, true);
                }
            }
            ContextMenuAction::FindInDiff => self.open_diff_find(),
            ContextMenuAction::GoToLine => self.open_go_to_line(),
            ContextMenuAction::ShowLineOrigin => {
                if let Some(line) = self.menu_line.take() {
                    self.find_line_origin(line);
                }
            }
            ContextMenuAction::MarkDiffWords | ContextMenuAction::HideDiffWords => self.flip_option("diff_changed_words"),
            ContextMenuAction::GoTo => {
                // The menu of a commit row, whichever pane has the keys.
                self.commit_list_focus = CommitListFocus::List;
                self.open_go();
            }
            ContextMenuAction::DiffFindNext => self.hop_diff_match(true),
            ContextMenuAction::DiffFindPrevious => self.hop_diff_match(false),
            ContextMenuAction::DiffFindOnly | ContextMenuAction::DiffFindAll => self.toggle_diff_fold(),
            ContextMenuAction::DiffFindDrop => self.drop_diff_find(),
            ContextMenuAction::FindFile => self.open_file_find(),
            ContextMenuAction::FileFindNext => self.hop_file_match(true),
            ContextMenuAction::FileFindPrevious => self.hop_file_match(false),
            ContextMenuAction::FileFindOnly | ContextMenuAction::FileFindAll => self.toggle_file_filter(),
            ContextMenuAction::FileFindDrop => self.drop_file_find(),
            ContextMenuAction::SearchCommits => self.open_search(),
            ContextMenuAction::SearchNext => self.move_search_match(true),
            ContextMenuAction::SearchPrevious => self.move_search_match(false),
            ContextMenuAction::SearchOnly | ContextMenuAction::SearchAll => self.toggle_search_filter(),
            ContextMenuAction::SearchDrop => self.clear_search_results(),
            ContextMenuAction::CopyFilePath
            | ContextMenuAction::CopyFileFullPath
            | ContextMenuAction::CopyFileName
            | ContextMenuAction::CopyFilePathLine
            | ContextMenuAction::FindFileInHistory
            | ContextMenuAction::ShowOnlyFile
            | ContextMenuAction::ShowAllFiles
            | ContextMenuAction::StageFile
            | ContextMenuAction::DiscardFile
            | ContextMenuAction::DeleteFile
            | ContextMenuAction::StashFile
            | ContextMenuAction::OpenFolder
            | ContextMenuAction::ResolveConflict
            | ContextMenuAction::OpenInEditor => self.run_file_menu_action(action),
            // What Esc does in the folder the list stands in. Not the key
            // itself: Esc first drops a search, and the entry says "up".
            ContextMenuAction::FolderUp => {
                let repo = self.repo_path.clone();
                if let Some(staging) = self.staging.as_mut() {
                    staging.leave_folder(&repo);
                }
            }
            ContextMenuAction::ViewDetails | ContextMenuAction::HideDetails => {
                self.toggle_commit_diff();
            }
            ContextMenuAction::CopyHash
            | ContextMenuAction::CopyAuthor
            | ContextMenuAction::CopyCommitMessage
            | ContextMenuAction::CopyChangedFiles
            | ContextMenuAction::CopyAllInfo
            | ContextMenuAction::CopyDiffPatch => self.copy_commit_context(action),
            ContextMenuAction::GotoMergeCommit => self.jump_to_merge_point(),
            ContextMenuAction::DrillIntoMerge => self.drill_into_merge_of_selected(),
            ContextMenuAction::PasteClipboard
                if menu.clipboard_available && self.can_paste_here() =>
            {
                self.paste_from_clipboard();
            }
            // Paste with nothing to paste, or nowhere to: nothing happens.
            ContextMenuAction::PasteClipboard => {}
            ContextMenuAction::ShowRefsHere => self.show_refs_at_selected_commit(),
            ContextMenuAction::NewBranchHere => self.ask_new_ref_at_selected_commit(false),
            ContextMenuAction::NewTagHere => self.ask_new_ref_at_selected_commit(true),
            ContextMenuAction::PushUpToHere => self.ask_push_up_to_selected(),
            ContextMenuAction::Pull => self.pull(),
            ContextMenuAction::PickCommit => self.ask_pick(),
            ContextMenuAction::RevertCommit => self.ask_revert(),
            ContextMenuAction::PutStagedInto => self.ask_put_into(),
            ContextMenuAction::DeleteCommit => self.ask_delete_commit(),
            ContextMenuAction::PaneCommitFilter => self.open_commit_filter(),
            ContextMenuAction::OptionCopyDescription => self.copy_option_description(),
            ContextMenuAction::CopyDetails => self.copy_details(),
            ContextMenuAction::CopyDiff => self.copy_diff(),
            ContextMenuAction::CopyFileDiff => self.copy_file_diff(),
            ContextMenuAction::CopyStagedDiff => self.copy_changes(true),
            ContextMenuAction::CopyUnstagedDiff => self.copy_changes(false),
            // The key itself: what it asks, the entry asks.
            ContextMenuAction::ViewKey(entry) => {
                self.handle_key(KeyEvent::new(entry.key, KeyModifiers::NONE));
            }
            ContextMenuAction::PaneCommitCopyHash | ContextMenuAction::PaneCommitCopySubject => {
                self.copy_pane_commit(action == ContextMenuAction::PaneCommitCopyHash)
            }
            ContextMenuAction::RepoCopyName
            | ContextMenuAction::RepoCopyPath
            | ContextMenuAction::RepoCopyBranch
            | ContextMenuAction::RepoCopyOrigin
            | ContextMenuAction::RepoCopyInfo
            | ContextMenuAction::RepoOpen
            | ContextMenuAction::RepoAdd
            | ContextMenuAction::RepoForget => self.run_repo_menu_action(action),
            ContextMenuAction::ReflogNewBranch
            | ContextMenuAction::ReflogNewTag
            | ContextMenuAction::ReflogPick
            | ContextMenuAction::ReflogBranchAgain
            | ContextMenuAction::ReflogSwitch
            | ContextMenuAction::ReflogShowInList
            | ContextMenuAction::ReflogEntryDiff
            | ContextMenuAction::ReflogCopyHash
            | ContextMenuAction::ReflogCopySelector
            | ContextMenuAction::ReflogPutBack => self.run_reflog_menu_action(action),
            ContextMenuAction::CompareMark
            | ContextMenuAction::CompareWithMarked
            | ContextMenuAction::CompareMarkInstead
            | ContextMenuAction::CompareUnmark
            | ContextMenuAction::CompareForgetMark
            | ContextMenuAction::CompareWithCurrent
            | ContextMenuAction::CompareWithDisk
            | ContextMenuAction::CompareSinceParted
            | ContextMenuAction::CompareAsTheyAre => self.run_compare_action(action),
            ContextMenuAction::Conflict(entry) => self.run_conflict_entry(entry),
            ContextMenuAction::Web(entry) => self.run_web_entry(entry),
            ContextMenuAction::ResetSoftHere => self.ask_reset_soft_to_selected(),
            ContextMenuAction::EditCommit => {
                if !self.full_history_required("editing commits") {
                    self.enter_edit();
                }
            }
            ContextMenuAction::SquashFromHere => {
                if !self.full_history_required("starting squash") {
                    self.enter_squash();
                }
            }
        }
    }

    // ── App impl: the entries about a file ────────────────

    /// Run an entry about the file the menu was opened on.
    fn run_file_menu_action(&mut self, action: ContextMenuAction) {
        let Some(MenuFile { path, line, .. }) = self.menu_file.take() else {
            return;
        };
        let root = self.files_root();
        if let Some(text) = file_copy_text(action, root.as_deref(), &path, line) {
            self.status_message = Some(match self.write_clipboard_text(&text) {
                true => format!("Copied: {text}"),
                false => "Clipboard copy unavailable.".into(),
            });
            return;
        }
        // The row of the file in the files pane on screen.
        let row = self.files_pane().and_then(|pane| {
            let file = pane.paths.iter().position(|listed| *listed == path)?;
            Some(file + usize::from(pane.all_row))
        });
        match action {
            ContextMenuAction::ShowAllFiles => self.pick_files_row(0),
            ContextMenuAction::ShowOnlyFile => {
                if let Some(row) = row {
                    self.pick_files_row(row);
                }
            }
            ContextMenuAction::StageFile | ContextMenuAction::DiscardFile | ContextMenuAction::DeleteFile => {
                if let Some(row) = row {
                    let key = match action {
                        ContextMenuAction::StageFile => ' ',
                        ContextMenuAction::DiscardFile => 'x',
                        _ => 'd',
                    };
                    self.pick_files_row(row);
                    // With the keys in the diff they mean a hunk there.
                    if let Some(staging) = self.staging.as_mut() {
                        staging.focus = crate::app::features::staging::StagingFocus::FileList;
                    }
                    self.process_key(KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE));
                }
            }
            ContextMenuAction::StashFile => {
                if let Some(row) = row {
                    self.pick_files_row(row);
                    self.request_stash(true);
                }
            }
            // What Enter does on the row of a folder.
            ContextMenuAction::OpenFolder => {
                let repo = self.repo_path.clone();
                if let (Some(row), Some(staging)) = (row, self.staging.as_mut()) {
                    staging.select_by(&repo, row as isize - staging.list_state.selected().unwrap_or(0) as isize);
                    staging.enter_folder(&repo);
                }
            }
            ContextMenuAction::ResolveConflict => self.open_conflict(&path),
            ContextMenuAction::FindFileInHistory => self.find_file_in_history(&path),
            ContextMenuAction::OpenInEditor => self.ask_for_editor(root.as_deref(), &path),
            _ => {}
        }
    }

    /// Search the commit list for the commits that changed `path`: the
    /// search popup's File field alone, run at once. The popup stays
    /// open when the search has something to say (no match, still
    /// loading).
    fn find_file_in_history(&mut self, path: &str) {
        self.switch_to_bare_view(1);
        if !matches!(self.mode(), Mode::Normal) {
            return;
        }
        self.open_search();
        self.search.values = Default::default();
        self.search.values[SearchField::File.index()] = path.to_string();
        self.execute_search();
    }

    /// Ask the main loop to hand the terminal to the user's editor with
    /// the file (`main.rs` does it before the next frame). Without
    /// `$VISUAL` / `$EDITOR`, or without the file in the working tree,
    /// the status line says so.
    pub(crate) fn ask_for_editor(&mut self, root: Option<&std::path::Path>, path: &str) {
        let editor = ["VISUAL", "EDITOR"]
            .iter()
            .filter_map(|name| std::env::var(name).ok())
            .find(|editor| !editor.trim().is_empty());
        match (editor, file_on_disk(root, path)) {
            (Some(editor), Some(file)) => self.editor_request = Some((editor, file)),
            (None, _) => self.status_message = Some("No editor: set $VISUAL or $EDITOR.".into()),
            (_, None) => self.status_message = Some(format!("{path} is not in the working tree.")),
        }
    }

    // ── App impl: copying commit data ────────────────

    /// Copy what `action` names about the selected commit to the clipboard
    /// and say in the status line how it went. Reads from git what is not
    /// loaded yet. An action that is not a copy copies nothing.
    pub(crate) fn copy_commit_context(&mut self, action: ContextMenuAction) {
        let Some(hash) = self.selected_commit().map(|commit| commit.hash.clone()) else {
            self.status_message = Some("No commit selected.".into());
            return;
        };

        if let Err(error) = self.load_commit_copy_data(&hash, action) {
            self.status_message = Some(format!("Unable to load commit data: {error}"));
            return;
        }

        let Some(commit) = self.selected_commit() else {
            self.status_message = Some("No commit selected.".into());
            return;
        };
        let hash = commit.hash.clone();
        let author = if commit.author_email.is_empty() {
            commit.author_name.clone()
        } else {
            format!("{} <{}>", commit.author_name, commit.author_email)
        };
        let message = commit
            .full_message
            .clone()
            .unwrap_or_else(|| commit.message.clone());
        let files = self
            .commit_diff_file_cache
            .get(&hash)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let stats = self.stats_cache.get(&hash);
        let text = match action {
            ContextMenuAction::CopyHash => hash,
            ContextMenuAction::CopyAuthor => author,
            ContextMenuAction::CopyCommitMessage => message,
            ContextMenuAction::CopyChangedFiles => Self::format_changed_files_info(stats, files),
            ContextMenuAction::CopyDiffPatch => match git::get_commit_patch(&self.repo_path, &hash)
            {
                Ok(patch) => patch,
                Err(error) => {
                    self.status_message = Some(format!("Unable to load patch: {error}"));
                    return;
                }
            },
            ContextMenuAction::CopyAllInfo => format!(
                "Hash: {}\nAuthor: {}\nDate: {}\n{}\n\nMessage:\n{}\n\nFiles:\n{}",
                commit.hash,
                author,
                commit.date_display_text(),
                Self::format_change_summary(stats),
                message,
                Self::format_file_entries(files),
            ),
            // Not about a commit: no text, reported below as "not loaded".
            _ => String::new(),
        };
        if text.is_empty() {
            self.status_message = Some("Requested commit data is not loaded yet.".into());
        } else if self.write_clipboard_text(&text) {
            self.status_message = Some(format!(
                "Copied {} characters to clipboard.",
                text.chars().count()
            ));
        } else {
            self.status_message = Some("Clipboard copy unavailable.".into());
        }
    }

    /// Make sure the caches hold what `action` needs about the commit
    /// `hash` (stats, e-mail, whole message, file list). Reads only what
    /// is missing; Err is the git error as text.
    pub(crate) fn load_commit_copy_data(
        &mut self,
        hash: &str,
        action: ContextMenuAction,
    ) -> std::result::Result<(), String> {
        let needs_author = matches!(
            action,
            ContextMenuAction::CopyAuthor | ContextMenuAction::CopyAllInfo
        );
        let needs_message = matches!(
            action,
            ContextMenuAction::CopyCommitMessage | ContextMenuAction::CopyAllInfo
        );
        let needs_changed_files = matches!(
            action,
            ContextMenuAction::CopyChangedFiles | ContextMenuAction::CopyAllInfo
        );

        if needs_changed_files && !self.stats_cache.contains_key(hash) {
            let stats =
                git::get_commit_stats(&self.repo_path, hash).map_err(|error| error.to_string())?;
            self.stats_cache.insert(hash.to_string(), stats);
        }
        let commit_idx = self.commit_position(hash);
        if needs_author
            && let Some(idx) = commit_idx
            && self.commits[idx].author_email.is_empty()
        {
            let email = git::get_commit_author_email(&self.repo_path, hash)
                .map_err(|error| error.to_string())?;
            self.commits[idx].author_email = email;
        }
        if needs_message
            && let Some(idx) = commit_idx
            && self.commits[idx].full_message.is_none()
        {
            let message = git::get_commit_full_message(&self.repo_path, hash)
                .map_err(|error| error.to_string())?;
            self.commits[idx].full_message = Some(message);
        }
        if needs_changed_files && !self.commit_diff_file_cache.contains_key(hash) {
            let diff =
                git::get_commit_diff(&self.repo_path, hash).map_err(|error| error.to_string())?;
            let lines: Vec<String> = diff.lines().map(String::from).collect();
            self.commit_diff_file_cache
                .insert(hash.to_string(), parse_diff_files(&lines));
            self.commit_diff_cache
                // Keep lines the diff pane has already cached.
                .entry(hash.to_string())
                .or_insert(lines);
        }
        Ok(())
    }

    /// Text of "Copy changed files info": the counts, then one numbered
    /// line per file. Stats that are missing count as zero.
    pub(crate) fn format_changed_files_info(
        stats: Option<&git::CommitStats>,
        files: &[CommitDiffFile],
    ) -> String {
        let stats = stats.cloned().unwrap_or(git::CommitStats {
            files_added: 0,
            files_modified: 0,
            files_deleted: 0,
            lines_inserted: 0,
            lines_deleted: 0,
        });
        let file_count = stats.files_added + stats.files_modified + stats.files_deleted;
        let entries = Self::format_file_entries(files);
        let header = format!(
            "Files: +{} ~{} -{}\n\nChanges: +{} -{} ({} files):",
            stats.files_added,
            stats.files_modified,
            stats.files_deleted,
            stats.lines_inserted,
            stats.lines_deleted,
            file_count
        );
        if entries.is_empty() {
            header
        } else {
            format!("{header}\n{entries}")
        }
    }

    /// The two count lines of "Copy info": lines changed, then files.
    pub(crate) fn format_change_summary(stats: Option<&git::CommitStats>) -> String {
        let stats = stats.cloned().unwrap_or(git::CommitStats {
            files_added: 0,
            files_modified: 0,
            files_deleted: 0,
            lines_inserted: 0,
            lines_deleted: 0,
        });
        let file_count = stats.files_added + stats.files_modified + stats.files_deleted;
        [
            format!(
                "Changes: +{} -{} ({} files)",
                stats.lines_inserted, stats.lines_deleted, file_count
            ),
            format!(
                "Files: +{} ~{} -{}",
                stats.files_added, stats.files_modified, stats.files_deleted
            ),
        ]
        .join("\n")
    }

    /// One line per file: `1. +3 -1  path`. Empty when there are no files.
    pub(crate) fn format_file_entries(files: &[CommitDiffFile]) -> String {
        files
            .iter()
            .enumerate()
            .map(|(index, file)| {
                format!(
                    "{}. +{} -{}  {}",
                    index + 1,
                    file.additions,
                    file.deletions,
                    file.path
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(test)]
mod tests {
    use crate::app::App;
    use crate::app::features::commit_list::testing::{
        app_with, dirty_files, linear, set_screen,
    };
    use crate::app::models::{CommitDiffFile, ContextMenuAction};
    use crate::git::CommitStats;

    fn stats() -> CommitStats {
        CommitStats {
            files_added: 1,
            files_modified: 2,
            files_deleted: 3,
            lines_inserted: 40,
            lines_deleted: 5,
        }
    }

    fn files() -> Vec<CommitDiffFile> {
        [("src/a.rs", 30, 5), ("b.txt", 10, 0)]
            .into_iter()
            .map(|(path, additions, deletions)| CommitDiffFile {
                path: path.into(),
                diff_line: 0,
                additions,
                deletions,
                status: 'M',
            })
            .collect()
    }

    /// The copy entries of a file menu: the path as git names it, the
    /// path from the root of the working tree, the name, `path:line`.
    #[test]
    fn copy_entries_of_a_file_give_its_path_name_and_line() {
        use ContextMenuAction::*;
        let root = std::path::Path::new("/work/repo");
        let text = |action, root, line| super::file_copy_text(action, root, "src/app/a.rs", line);
        assert_eq!(text(CopyFilePath, None, None).as_deref(), Some("src/app/a.rs"));
        // With the separator of the system all the way.
        let full = std::path::Path::new("/work/repo/src/app/a.rs").components().collect::<std::path::PathBuf>();
        assert_eq!(text(CopyFileFullPath, Some(root), None), Some(full.display().to_string()));
        #[cfg(unix)]
        assert_eq!(full.to_str(), Some("/work/repo/src/app/a.rs"));
        assert_eq!(text(CopyFileFullPath, None, None), None, "a bare repository has no full path");
        assert_eq!(text(CopyFileName, None, None).as_deref(), Some("a.rs"));
        assert_eq!(text(CopyFilePathLine, None, Some(12)).as_deref(), Some("src/app/a.rs:12"));
        assert_eq!(text(CopyFilePathLine, None, None), None);
        assert_eq!(text(OpenInEditor, Some(root), Some(1)), None, "not a copy");
    }

    /// What "Copy changed files info" puts on the clipboard.
    #[test]
    fn changed_files_text_has_the_numbers_and_one_line_a_file() {
        assert_eq!(
            App::format_changed_files_info(Some(&stats()), &files()),
            "Files: +1 ~2 -3\n\nChanges: +40 -5 (6 files):\n1. +30 -5  src/a.rs\n2. +10 -0  b.txt"
        );
        // Not read yet: zeros, and no list.
        assert_eq!(
            App::format_changed_files_info(None, &[]),
            "Files: +0 ~0 -0\n\nChanges: +0 -0 (0 files):"
        );
    }

    #[test]
    fn change_summary_is_two_lines() {
        assert_eq!(
            App::format_change_summary(Some(&stats())),
            "Changes: +40 -5 (6 files)\nFiles: +1 ~2 -3"
        );
        assert_eq!(
            App::format_change_summary(None),
            "Changes: +0 -0 (0 files)\nFiles: +0 ~0 -0"
        );
        assert_eq!(App::format_file_entries(&[]), "");
    }

    /// The copy actions come first and are the whole menu of the panes
    /// that only show the commit.
    #[test]
    fn list_menu_starts_with_the_copy_actions_and_ends_with_the_rewriting_ones() {
        let app = app_with(linear(3), "menu-actions");
        let copy = App::commit_copy_context_actions();
        let all = app.commit_list_context_actions();
        assert_eq!(all[..copy.len()], copy[..]);
        assert!(copy.iter().all(|action| !action.is_destructive()));
        let first_rewriting = all.iter().position(|action| action.is_destructive()).unwrap();
        assert!(
            all[first_rewriting..].iter().all(|action| action.is_destructive()),
            "nothing harmless under the fence"
        );
        assert_eq!(
            all[first_rewriting..],
            [
                ContextMenuAction::EditCommit,
                ContextMenuAction::SquashFromHere,
                ContextMenuAction::DeleteCommit,
                ContextMenuAction::ResetSoftHere
            ]
        );
        let mut unique = all.clone();
        unique.dedup();
        assert_eq!(unique.len(), all.len());
    }

    /// A menu with nothing in it is not opened.
    #[test]
    fn empty_menu_is_not_opened() {
        let mut app = app_with(linear(3), "menu-empty");
        app.open_context_menu(5, 5, Vec::new());
        assert!(app.context_menu.is_none());
        // Blank text selected is nothing to copy.
        app.text_selection = Some(crate::app::models::TextSelection {
            text: "   ".into(),
            ..Default::default()
        });
        app.open_context_menu(5, 5, Vec::new());
        assert!(app.context_menu.is_none());
    }

    /// Where a right click means "this commit": its info pane, its patch,
    /// its details — when a commit is selected.
    #[test]
    fn panes_of_the_commit_are_its_context() {
        let mut app = app_with(linear(3), "menu-context-position");
        set_screen(100, 30);
        app.list_state.select(Some(1));
        let details = app.commit_details_region().unwrap();
        assert!(app.is_commit_context_position(details.x + 1, details.y + 1));
        assert!(!app.is_commit_context_position(70, 5), "no diff pane there");
        app.show_commit_diff = true;
        assert!(app.is_commit_context_position(70, 5));
        assert!(!app.is_commit_context_position(5, 5), "the list has its own menu");
        assert!(!app.is_commit_context_position(5, 29), "the status line");

        app.set_working_tree(dirty_files());
        app.list_state.select(Some(0));
        assert!(!app.is_commit_context_position(70, 5), "row 0 is no commit");
    }

    /// A copy action on a row that is no commit says so and copies nothing.
    #[test]
    fn copy_without_a_commit_says_so() {
        let mut app = app_with(linear(3), "menu-copy-none");
        app.set_working_tree(dirty_files());
        app.list_state.select(Some(0));
        app.copy_commit_context(ContextMenuAction::CopyHash);
        assert_eq!(app.status_message.as_deref(), Some("No commit selected."));
    }

    /// What a copy action needs is read before it copies: only that.
    #[test]
    fn copy_actions_read_what_they_need_from_the_repository() {
        use crate::git::refs::testing::repo;
        let dir = repo("menu-copy-data");
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        let commits = crate::git::load_commits(&dir, app.commit_sort).unwrap();
        app.replace_commits(commits);
        let hash = app.commits[0].hash.clone();
        assert_eq!(app.commits[0].message, "main two");

        app.load_commit_copy_data(&hash, ContextMenuAction::CopyHash).unwrap();
        assert!(app.stats_cache.is_empty() && app.commit_diff_cache.is_empty());
        assert!(app.commits[0].full_message.is_none());

        app.load_commit_copy_data(&hash, ContextMenuAction::CopyAuthor).unwrap();
        assert_eq!(app.commits[0].author_email, "t@t");
        assert!(app.commits[0].full_message.is_none());

        app.load_commit_copy_data(&hash, ContextMenuAction::CopyCommitMessage).unwrap();
        assert_eq!(app.commits[0].full_message.as_deref().map(str::trim), Some("main two"));
        assert!(app.stats_cache.is_empty());

        app.load_commit_copy_data(&hash, ContextMenuAction::CopyChangedFiles).unwrap();
        assert_eq!(app.stats_cache[&hash].files_added, 1);
        let files = &app.commit_diff_file_cache[&hash];
        assert_eq!((files[0].path.as_str(), files[0].status), ("b.txt", 'A'));
        assert_eq!(
            App::format_changed_files_info(app.stats_cache.get(&hash), files),
            "Files: +1 ~0 -0\n\nChanges: +1 -0 (1 files):\n1. +1 -0  b.txt"
        );

        // A hash git does not know: an error, not a panic.
        let failed = app.load_commit_copy_data("0000000", ContextMenuAction::CopyAllInfo);
        assert!(failed.is_err());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

#[cfg(test)]
mod copy_tests {
    /// The rows of a picture are cells of colour for the pane: a copied
    /// diff has the words about the file and none of them.
    #[test]
    fn a_copied_diff_has_no_picture_rows() {
        let picture = format!("{}ff0000ff0000", crate::git::binary::PICTURE_ROW);
        let lines = ["diff --git a/a.png b/a.png", "size 3 B (new)", picture.as_str(), "+text"];
        assert_eq!(
            super::diff_text(lines.iter()),
            ("diff --git a/a.png b/a.png\nsize 3 B (new)\n+text".to_string(), 3)
        );
    }
}

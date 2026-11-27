//! Right-click / `.` context menu: building actions, executing them and
//! copying commit data to the clipboard.

use crate::app::App;
use crate::app::models::{
    CommitDiffFile, CommitListFocus, ContextMenuAction, ContextMenuState, parse_diff_files,
};
use crate::git;

// ── App impl: opening the menu ────────────────

impl App {
    /// Does a right click at this cell get the commit's copy menu? Yes
    /// inside the diff panes (info, patch) and the Details pane, while a
    /// commit is selected.
    pub(crate) fn is_commit_context_position(&self, column: u16, row: u16) -> bool {
        self.selected_commit().is_some()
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

    /// The full menu of a commit in the list: the copy entries, the jumps,
    /// then what changes the repository.
    pub(crate) fn commit_list_context_actions(&self) -> Vec<ContextMenuAction> {
        let mut actions = Self::commit_copy_context_actions();
        actions.push(ContextMenuAction::GotoMergeCommit);
        actions.push(ContextMenuAction::DrillIntoMerge);
        actions.push(if self.show_commit_diff {
            ContextMenuAction::HideDetails
        } else {
            ContextMenuAction::ViewDetails
        });
        actions.push(ContextMenuAction::ShowRefsHere);
        actions.push(ContextMenuAction::NewBranchHere);
        actions.push(ContextMenuAction::NewTagHere);
        actions.push(ContextMenuAction::PushUpToHere);
        actions.push(ContextMenuAction::Pull);
        // Destructive entries go last; the renderer fences them off.
        actions.push(ContextMenuAction::EditCommit);
        actions.push(ContextMenuAction::SquashFromHere);
        actions.push(ContextMenuAction::ResetSoftHere);
        actions
    }

    /// `.`: open the menu of the focused pane at its top left corner. The
    /// list gets the full menu, the diff info and patch panes the copy
    /// entries; the Files and Details panes have none.
    pub(crate) fn open_context_menu_for_active_pane(&mut self) {
        if self.selected_commit().is_none() {
            self.status_message = Some("No commit selected.".into());
            return;
        }

        let pane_and_actions = match self.commit_list_focus {
            CommitListFocus::List => self
                .commit_list_regions()
                .map(|(list, _)| (list, self.commit_list_context_actions())),
            CommitListFocus::DiffInfo | CommitListFocus::Diff if self.show_commit_diff => {
                self.commit_diff_regions().map(|(info, diff)| {
                    let pane = if self.commit_list_focus == CommitListFocus::DiffInfo {
                        info
                    } else {
                        diff
                    };
                    (pane, Self::commit_copy_context_actions())
                })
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

    // ── App impl: running an entry ────────────────

    /// Run the selected entry. The menu is closed first, whatever the entry.
    pub(crate) fn execute_context_menu_action(&mut self) {
        let Some(menu) = self.context_menu.take() else {
            return;
        };
        let Some(action) = menu.actions.get(menu.selected).copied() else {
            return;
        };
        match action {
            ContextMenuAction::CopySelection => self.copy_selected_text(),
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
            ContextMenuAction::CopySelection
            | ContextMenuAction::ViewDetails
            | ContextMenuAction::HideDetails
            | ContextMenuAction::GotoMergeCommit
            | ContextMenuAction::DrillIntoMerge
            | ContextMenuAction::PasteClipboard
            | ContextMenuAction::ShowRefsHere
            | ContextMenuAction::NewBranchHere
            | ContextMenuAction::NewTagHere
            | ContextMenuAction::PushUpToHere
            | ContextMenuAction::Pull
            | ContextMenuAction::ResetSoftHere
            | ContextMenuAction::EditCommit
            | ContextMenuAction::SquashFromHere => String::new(),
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

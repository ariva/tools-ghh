//! Mouse text selection: panel bounds, extracted text and scroll behaviour.

use crate::app::App;
use crate::app::models::{Mode, TextSelection, VisibleRow};
use ratatui::layout::Rect;

impl App {
    /// The inside of the pane under the mouse (its border left out), as
    /// inclusive screen cells `(left, top, right, bottom)`: a selection cannot
    /// leave these. Not over a pane: the inside of the whole screen. `None`
    /// only when the screen size is unknown.
    pub(crate) fn text_selection_panel_bounds(
        &self,
        column: u16,
        row: u16,
    ) -> Option<(u16, u16, u16, u16)> {
        let mut regions = Vec::new();
        match self.mode() {
            Mode::Normal => {
                if let Some((list, _)) = self.commit_list_regions() {
                    regions.push(list);
                }
                if let Some((info, diff)) = self.commit_diff_regions() {
                    regions.extend([info, diff]);
                }
                if let Some(details) = self.commit_details_region() {
                    regions.push(details);
                }
            }
            Mode::Staging => {
                if let Some((files, diff, _)) = self.staging_regions() {
                    regions.extend([files, diff]);
                }
            }
            // The other views: no pane text for the "whole pane" steps
            // (`text_selection_panel_text`), so what is selected there is
            // what is on screen. "Copy description" and "Copy details" of
            // the menus have the whole text, not wrapped.
            Mode::Options => {
                if let Some((list, about, button)) = self.options_regions() {
                    regions.extend([list, about, button]);
                }
            }
            Mode::Stash => {
                if let Some((list, _, details)) = self.stash_regions() {
                    regions.extend([list, details]);
                }
            }
            Mode::UndoList => {
                if let Some((list, _, details)) = self.undo_regions() {
                    regions.extend([list, details]);
                }
            }
            Mode::Reflog => {
                if let Some((list, _, details)) = self.reflog_regions() {
                    regions.extend([list, details]);
                }
            }
            Mode::Refs => {
                if let Some((list, commits, _, details)) = self.refs_regions() {
                    regions.extend([list, commits, details]);
                }
            }
            Mode::Repos => {
                if let Some((list, commits, _, details)) = self.repos_regions() {
                    regions.extend([list, commits, details]);
                }
            }
            Mode::Conflict => {
                let (first, others) = crate::app::layout::conflict_regions_in(Self::screen_area()?);
                regions.push(first);
                regions.extend(others.into_iter().flat_map(|(right, lower)| [right, lower]));
            }
            Mode::Compare => {
                if let Some((commits, _, details)) = self.compare_regions() {
                    regions.extend([commits, details]);
                }
            }
            _ => {}
        }
        // The Files column and the patch of those views.
        if self.selection_is_cells_only()
            && let Some((files, patch)) = self.files_patch_regions()
        {
            regions.extend([files, patch]);
        }
        // Step inside the border on every side; a pane too small for that
        // still gives one cell.
        // The line numbers of a diff are no text: its pane starts after
        // them.
        let diff_pane = match self.mode() {
            Mode::Normal => self.commit_diff_regions().map(|(_, diff)| diff),
            Mode::Staging => self.staging_regions().map(|(_, diff, _)| diff),
            _ => self.files_patch_regions().map(|(_, patch)| patch),
        };
        let region = regions
            .into_iter()
            .find(|region| Self::rect_contains(*region, column, row))
            .or_else(Self::screen_area)?;
        let gutter = match diff_pane == Some(region) {
            true => self.diff_look.gutter,
            false => match &self.conflict {
                Some(view) if matches!(self.mode(), Mode::Conflict) && view.explained.is_none() => view.gutter(),
                _ => 0,
            },
        };
        let left = region.x.saturating_add(1).saturating_add(gutter);
        let top = region.y.saturating_add(1);
        let right = region.right().saturating_sub(2).max(left);
        let bottom = region.bottom().saturating_sub(2).max(top);
        Some((left, top, right, bottom))
    }

    /// The view on screen keeps a mouse selection as cells of the screen
    /// only: nothing moves it along when a pane scrolls or shows another
    /// text, so every key and every wheel notch drops it (`handle_key`,
    /// `handle_mouse`). All views but the commit list and staging, which
    /// follow their panes (`preserve_text_selection_on_scroll`).
    pub(crate) fn selection_is_cells_only(&self) -> bool {
        matches!(
            self.mode(),
            Mode::Options | Mode::Stash | Mode::UndoList | Mode::Refs | Mode::Repos | Mode::Reflog | Mode::Compare | Mode::Conflict
                | Mode::Debugger
        )
    }

    /// Whether the screen cell lies inside the current selection, read as
    /// text is: row by row, whichever way it was dragged.
    pub(crate) fn selection_contains(&self, column: u16, row: u16) -> bool {
        self.text_selection.as_ref().is_some_and(|selection| {
            let start = (selection.start_row, selection.start_column);
            let end = (selection.end_row, selection.end_column);
            let (start, end) = if start <= end {
                (start, end)
            } else {
                (end, start)
            };
            (row, column) >= start && (row, column) <= end
        })
    }

    /// Drops the selection together with a drag in progress and the click
    /// remembered for a double click.
    pub(crate) fn clear_text_selection(&mut self) {
        self.text_selection = None;
        self.text_selection_drag_start = None;
        self.last_left_click = None;
    }

    /// Called after `pane` scrolled. A selection is kept in screen cells, so
    /// one made in that pane no longer covers the text it was drawn over: it
    /// is dropped. A selection in another pane stays. The direction and the
    /// amount are not used.
    pub(crate) fn preserve_text_selection_on_scroll(
        &mut self,
        pane: Rect,
        _scroll_down: bool,
        _amount: usize,
    ) {
        // A selection remembers the bounds of its pane (in a diff: after
        // the line numbers); the same bounds mean the same pane.
        let bounds = self.text_selection_panel_bounds(pane.x.saturating_add(1), pane.y.saturating_add(1));
        let selection_belongs_to_pane = self.text_selection.as_ref().is_some_and(|selection| {
            Some((
                selection.panel_start_column,
                selection.panel_start_row,
                selection.panel_end_column,
                selection.panel_end_row,
            )) == bounds
        });
        if selection_belongs_to_pane {
            self.clear_text_selection();
        }
    }

    /// The whole text of the pane under the mouse, one line a row, as it
    /// would be copied — not only the rows on screen. `None` outside every
    /// pane, in modes without selectable panes, and for a patch not read yet.
    pub(crate) fn text_selection_panel_text(&self, column: u16, row: u16) -> Option<String> {
        match self.mode() {
            Mode::Normal => {
                if let Some((info, diff)) = self.commit_diff_regions() {
                    if Self::rect_contains(diff, column, row) {
                        // Folded to the matches of its search: the text the
                        // pane shows.
                        return self.shown_diff_lines().map(|lines| {
                            self.diff_look.find.folded(lines).map_or(lines, |fold| &fold.lines[..]).join("\n")
                        });
                    }
                    if Self::rect_contains(info, column, row) {
                        let commit = self.selected_commit()?;
                        let stats = self.stats_cache.get(&commit.hash);
                        let files = self
                            .commit_diff_file_cache
                            .get(&commit.hash)
                            .map(Vec::as_slice)
                            .unwrap_or_default();
                        let author = if commit.author_email.is_empty() {
                            commit.author_name.clone()
                        } else {
                            format!("{} <{}>", commit.author_name, commit.author_email)
                        };
                        let message = commit.full_message.as_deref().unwrap_or(&commit.message);
                        return Some(format!(
                            "Hash: {}\nAuthor: {}\nDate: {}\n{}\n\nMessage:\n{}\n\nFiles:\n{}",
                            commit.hash,
                            author,
                            commit.date_display_text(),
                            Self::format_change_summary(stats),
                            message,
                            Self::format_file_entries(files),
                        ));
                    }
                }
                if self
                    .commit_details_region()
                    .is_some_and(|details| Self::rect_contains(details, column, row))
                {
                    let commit = self.selected_commit()?;
                    let author = if commit.author_email.is_empty() {
                        commit.author_name.clone()
                    } else {
                        format!("{} <{}>", commit.author_name, commit.author_email)
                    };
                    return Some(format!(
                        "Hash: {}\nAuthor: {}\nDate: {}\nMessage: {}\n{}",
                        commit.hash,
                        author,
                        commit.date_display_text(),
                        commit.message,
                        Self::format_change_summary(self.stats_cache.get(&commit.hash)),
                    ));
                }
                self.commit_list_regions().and_then(|(list, _)| {
                    Self::rect_contains(list, column, row).then(|| {
                        self.visible
                            .iter()
                            .map(|row| match row {
                                VisibleRow::Commit { idx, .. }
                                | VisibleRow::DrillHeader { idx, .. } => self
                                    .commits
                                    .get(*idx)
                                    .map(|commit| {
                                        format!(
                                            "{} {} {} {}",
                                            commit.short_hash(),
                                            commit.date_display_text(),
                                            commit.author_name,
                                            commit.message
                                        )
                                    })
                                    .unwrap_or_default(),
                                VisibleRow::CollapsedBranch { count, .. } => {
                                    format!("... {count} commits hidden")
                                }
                                VisibleRow::WorkingTree => self.working_tree.title(),
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                })
            }
            Mode::Staging => {
                let (files, diff, _) = self.staging_regions()?;
                let staging = self.staging.as_ref()?;
                if Self::rect_contains(diff, column, row) {
                    let lines = &staging.diff_lines[..];
                    Some(self.diff_look.find.folded(lines).map_or(lines, |fold| &fold.lines[..]).join("\n"))
                } else if Self::rect_contains(files, column, row) {
                    Some(
                        staging
                            .files
                            .iter()
                            .map(|file| format!("[{}] {}", file.status_char, file.path))
                            .collect::<Vec<_>>()
                            .join("\n"),
                    )
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// Which line of the pane's text (see `text_selection_panel_text`) the
    /// screen row is: the pane's scroll position plus the row inside it.
    /// 0 outside every pane.
    pub(crate) fn text_selection_panel_line_index(&self, column: u16, row: u16) -> usize {
        match self.mode() {
            Mode::Normal => {
                if let Some((info, diff)) = self.commit_diff_regions() {
                    if Self::rect_contains(diff, column, row) {
                        return self.commit_diff_scroll
                            + usize::from(row.saturating_sub(diff.y + 1));
                    }
                    if Self::rect_contains(info, column, row) {
                        return self.commit_diff_info_scroll
                            + usize::from(row.saturating_sub(info.y + 1));
                    }
                }
                if let Some((list, _)) = self.commit_list_regions()
                    && Self::rect_contains(list, column, row)
                {
                    return self.list_state.offset() + usize::from(row.saturating_sub(list.y + 1));
                }
                self.commit_details_region()
                    .filter(|details| Self::rect_contains(*details, column, row))
                    .map_or(0, |details| usize::from(row.saturating_sub(details.y + 1)))
            }
            Mode::Staging => {
                let Some((files, diff, _)) = self.staging_regions() else {
                    return 0;
                };
                let Some(staging) = self.staging.as_ref() else {
                    return 0;
                };
                if Self::rect_contains(diff, column, row) {
                    staging.diff_scroll + usize::from(row.saturating_sub(diff.y + 1))
                } else if Self::rect_contains(files, column, row) {
                    staging.list_state.offset() + usize::from(row.saturating_sub(files.y + 1))
                } else {
                    0
                }
            }
            _ => 0,
        }
    }

    /// The pane's text from where the selection starts to the end of the
    /// pane's text: the first line cut at the start column, every later line
    /// whole. The end of the selection is not looked at here.
    pub(crate) fn text_selection_panel_text_from(
        &self,
        selection: &TextSelection,
    ) -> Option<String> {
        let full_text =
            self.text_selection_panel_text(selection.start_column, selection.start_row)?;
        let start_line =
            self.text_selection_panel_line_index(selection.start_column, selection.start_row);
        let start_column = usize::from(
            selection
                .start_column
                .saturating_sub(selection.panel_start_column),
        );
        let mut lines: Vec<String> = full_text
            .lines()
            .skip(start_line)
            .map(String::from)
            .collect();
        if let Some(first_line) = lines.first_mut() {
            *first_line = first_line.chars().skip(start_column).collect();
        }
        Some(lines.join("\n"))
    }

    /// Copies the selected text (trailing blanks cut) to the clipboard and
    /// says how it went. Does nothing without a selection.
    pub(crate) fn copy_selected_text(&mut self) {
        let Some(text) = self
            .text_selection
            .as_ref()
            .map(|selection| selection.text.trim_end().to_string())
        else {
            return;
        };
        if text.is_empty() {
            self.status_message = Some("No text selected.".into());
        } else if self.write_clipboard_text(&text) {
            self.status_message = Some(format!(
                "Copied {} characters to clipboard.",
                text.chars().count()
            ));
        } else {
            self.status_message = Some("Clipboard copy unavailable.".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::app::App;
    use crate::app::features::commit_list::testing::{
        app_with, dirty_files, merge_chain, press, set_screen,
    };
    use crate::app::models::{CommitListFocus, TextSelection};
    use crossterm::event::KeyCode;

    /// The merge chain on a 100x30 terminal with the diff pane shown.
    fn app(name: &str) -> App {
        let mut app = app_with(merge_chain(), name);
        set_screen(100, 30);
        app.show_commit_diff = true;
        app.select_commit_idx(2);
        app
    }

    /// A selection between two `(column, row)` cells.
    fn selection(start: (u16, u16), end: (u16, u16)) -> TextSelection {
        TextSelection {
            start_column: start.0,
            start_row: start.1,
            end_column: end.0,
            end_row: end.1,
            text: "picked".into(),
            ..Default::default()
        }
    }

    /// A selection lives inside the border of the pane it started in.
    #[test]
    fn selection_bounds_are_the_inside_of_the_pane_under_the_mouse() {
        let app = app("sel-bounds");
        let (list, _) = app.commit_list_regions().unwrap();
        let (info, patch) = app.commit_diff_regions().unwrap();
        let details = app.commit_details_region().unwrap();
        for pane in [list, info, patch, details] {
            assert_eq!(
                app.text_selection_panel_bounds(pane.x + 3, pane.y + 2),
                Some((pane.x + 1, pane.y + 1, pane.right() - 2, pane.bottom() - 2)),
                "{pane:?}"
            );
        }
        // Not over a pane (the title, the status line): the whole screen.
        assert_eq!(
            app.text_selection_panel_bounds(5, 0),
            Some((1, 1, 98, 28))
        );
    }

    /// A point is in the selection when it lies between its ends, read as
    /// text is: row by row. Dragged backwards is the same selection.
    #[test]
    fn selection_contains_what_lies_between_its_ends_in_reading_order() {
        let mut app = app("sel-contains");
        assert!(!app.selection_contains(5, 5), "nothing selected");
        for (start, end) in [((10, 4), (20, 6)), ((20, 6), (10, 4))] {
            app.text_selection = Some(selection(start, end));
            assert!(app.selection_contains(10, 4) && app.selection_contains(20, 6));
            assert!(app.selection_contains(99, 4), "the rest of the first row");
            assert!(app.selection_contains(0, 5), "a whole middle row");
            assert!(app.selection_contains(0, 6), "the last row up to its end");
            assert!(!app.selection_contains(9, 4), "before the start");
            assert!(!app.selection_contains(21, 6), "after the end");
            assert!(!app.selection_contains(15, 3) && !app.selection_contains(15, 7));
        }
    }

    /// "The whole pane" of the list is one line a row, also for the rows
    /// that are no commit.
    #[test]
    fn text_of_the_list_pane_has_one_line_a_row() {
        let mut app = app("sel-list-text");
        app.set_working_tree(dirty_files());
        app.select_commit_idx(1);
        app.toggle_collapse();
        let text = app.text_selection_panel_text(5, 5).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 6);
        assert_eq!(
            lines[0],
            "Uncommitted changes: 1 staged, 1 unstaged, 1 untracked"
        );
        assert!(lines[1].starts_with("hash0 ") && lines[1].ends_with("Author 0 subject-0"));
        assert_eq!(lines[3], "... 2 commits hidden");
        assert!(lines[5].ends_with("subject-5"));
    }

    /// The info pane gives the full message and file list, the Details
    /// pane the short form; the patch pane its lines once they are read.
    #[test]
    fn text_of_the_info_and_details_panes_is_the_commit() {
        let mut app = app("sel-pane-text");
        let (info, patch) = app.commit_diff_regions().unwrap();
        let details = app.commit_details_region().unwrap();
        let text = app
            .text_selection_panel_text(info.x + 2, info.y + 2)
            .unwrap();
        assert!(text.starts_with("Hash: hash2\nAuthor: Author 2 <a2@example.com>\nDate: "));
        assert!(text.contains("\n\nMessage:\nsubject-2\n\nbody of 2\n\nFiles:\n"));

        let text = app
            .text_selection_panel_text(details.x + 2, details.y + 2)
            .unwrap();
        assert!(text.starts_with("Hash: hash2\nAuthor: Author 2 <a2@example.com>\nDate: "));
        assert!(text.contains("\nMessage: subject-2\nChanges: +0 -0 (0 files)"));

        // The patch pane: the lines shown, nothing while they are not read.
        assert_eq!(app.text_selection_panel_text(patch.x + 2, patch.y + 2), None);
        app.commit_diff_cache
            .insert("hash2".into(), vec!["line one".into(), "line two".into()]);
        assert_eq!(
            app.text_selection_panel_text(patch.x + 2, patch.y + 2).as_deref(),
            Some("line one\nline two")
        );
        // Outside every pane there is no pane text.
        assert_eq!(app.text_selection_panel_text(5, 0), None);
    }

    /// The line a click is on, counted from the first line of the pane's
    /// text: the scroll position and the row under the mouse.
    #[test]
    fn line_under_the_mouse_counts_the_scroll_of_its_pane() {
        let mut app = app("sel-line-index");
        let (list, _) = app.commit_list_regions().unwrap();
        let (info, patch) = app.commit_diff_regions().unwrap();
        let details = app.commit_details_region().unwrap();
        app.commit_diff_scroll = 10;
        app.commit_diff_info_scroll = 4;
        *app.list_state.offset_mut() = 2;
        assert_eq!(app.text_selection_panel_line_index(patch.x + 2, patch.y + 1 + 3), 13);
        assert_eq!(app.text_selection_panel_line_index(info.x + 2, info.y + 1), 4);
        assert_eq!(app.text_selection_panel_line_index(list.x + 2, list.y + 1 + 1), 3);
        assert_eq!(app.text_selection_panel_line_index(details.x + 2, details.y + 1 + 2), 2);
        assert_eq!(app.text_selection_panel_line_index(5, 0), 0);
    }

    /// Scrolling a pane moves the text under a selection made in it: the
    /// selection is dropped. One made in another pane stays.
    #[test]
    fn scrolling_a_pane_drops_the_selection_made_in_it() {
        let mut app = app("sel-scroll");
        let (list, _) = app.commit_list_regions().unwrap();
        let (_, patch) = app.commit_diff_regions().unwrap();
        let in_pane = |app: &App, pane: ratatui::layout::Rect| {
            let (left, top, right, bottom) = app
                .text_selection_panel_bounds(pane.x + 2, pane.y + 2)
                .unwrap();
            TextSelection {
                panel_start_column: left,
                panel_start_row: top,
                panel_end_column: right,
                panel_end_row: bottom,
                ..selection((left, top), (left + 3, top))
            }
        };
        app.commit_list_focus = CommitListFocus::Diff;
        app.text_selection = Some(in_pane(&app, list));
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.commit_diff_scroll, 1);
        assert!(app.text_selection.is_some(), "the list did not scroll");

        app.text_selection = Some(in_pane(&app, patch));
        app.text_selection_drag_start = Some((1, 1));
        press(&mut app, KeyCode::Char('j'));
        assert!(app.text_selection.is_none());
        assert!(app.text_selection_drag_start.is_none() && app.last_left_click.is_none());
    }

    /// Ctrl+C with only blanks selected is not a copy: it is the quit key.
    #[test]
    fn ctrl_c_quits_when_nothing_real_is_selected() {
        use crossterm::event::{KeyEvent, KeyModifiers};
        let mut app = app("sel-ctrl-c");
        app.text_selection = Some(TextSelection {
            text: "   ".into(),
            ..Default::default()
        });
        assert!(app.process_key(KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL
        )));
    }

    /// Without a selection the copy is silent; one of only blanks gets
    /// "No text selected.".
    #[test]
    fn copying_an_empty_selection_says_so() {
        let mut app = app("sel-copy-empty");
        app.copy_selected_text();
        assert_eq!(app.status_message, None, "nothing selected: nothing said");
        app.text_selection = Some(TextSelection {
            text: " \n ".into(),
            ..Default::default()
        });
        app.copy_selected_text();
        assert_eq!(app.status_message.as_deref(), Some("No text selected."));
    }
}

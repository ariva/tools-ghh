//! Mouse handling: clicks, double-click word selection, drag selection and
//! mode-aware scrolling.

use crate::app::App;
use crate::app::features::diff_files::{DiffFiles, SideFocus};
use crate::app::models::{
    CommitListFocus, ContextMenuAction, Mode, ResizeTarget, TextSelection, VisibleRow,
};
use ratatui::layout::Rect;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use std::time::{Duration, Instant};

/// Two presses on the same spot within this time are a double click.
pub(crate) const DOUBLE_CLICK_INTERVAL: Duration = Duration::from_millis(400);

impl App {
    // ── App impl: routing ────────────────────────────────────────────────

    /// Router only: each popup/mode gets its own handler below. Order
    /// matters — overlays first, then menus, then selection, then modes.
    /// Returns `true` if the app should quit (a click on Yes of "Quit?").
    pub fn handle_mouse(&mut self, mouse: MouseEvent) -> bool {
        let came = Instant::now();
        self.note_view_status();
        let screen_before = self.current_screen();
        let click = match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => Some("click"),
            MouseEventKind::Down(MouseButton::Right) => Some("right click"),
            _ => None,
        };
        // As with the keys: not those of the debug log and the shell.
        let logged = click.filter(|_| !self.debug_log_shown() && !self.shell_shown());
        if let Some(does) = logged {
            self.pending_perf_action = None;
            self.event_bus.emit(crate::events::AppEvent::KeyPress {
                display: format!("column {}, row {}", mouse.column + 1, mouse.row + 1),
                click: true,
                screen: screen_before.clone(),
                does: Some(does.into()),
                took: None,
                at: crate::events::EventTime::now(),
            });
        }
        let mode_before = std::mem::discriminant(self.mode());
        let quit = self.route_mouse(mouse);
        // Another popup or view: nothing is selected in its input.
        if mode_before != std::mem::discriminant(self.mode()) {
            self.input_anchor = None;
        }
        // A click on the first line may have changed the view.
        self.follow_view_status();
        self.follow_hints_pane();
        let screen_after = self.current_screen();
        if screen_before != screen_after {
            self.event_bus.screen_changed(screen_before, screen_after, came);
        }
        if logged.is_some() {
            self.log_handled(came);
        }
        self.log_reading();
        quit
    }

    /// The routing itself (see `handle_mouse`).
    fn route_mouse(&mut self, mouse: MouseEvent) -> bool {
        // The shell of `!` is shown: the mouse is its own.
        if self.shell_has_input() {
            self.shell_mouse(mouse);
            return false;
        }
        // Hidden, it has a mark on the status row: a click shows it.
        if mouse.kind == MouseEventKind::Down(MouseButton::Left)
            && self.shell.shell.is_some()
            && !self.shell.shown
            && Self::screen_area().is_some_and(|area| {
                Self::rect_contains(crate::app::layout::shell_mark_rect_in(area), mouse.column, mouse.row)
            })
        {
            self.open_shell();
            return false;
        }
        let click = matches!(mouse.kind, MouseEventKind::Down(_));
        let left_click = mouse.kind == MouseEventKind::Down(MouseButton::Left);
        let right_click = mouse.kind == MouseEventKind::Down(MouseButton::Right);

        // A staging job writes the index: the popups and editors that
        // end in a change take no click until it is done (as no key but
        // Esc, `handle_key`).
        if click && !self.show_about && !self.show_help && self.write_mode_open() && self.index_busy() {
            return false;
        }
        if self.show_about {
            // Any click closes it; the wheel does nothing behind it.
            if click {
                self.show_about = false;
            }
            return false;
        }
        if self.switched_notice.is_some() {
            // A click on Close closes it; nothing behind it takes the mouse.
            let ok = Self::screen_area().map(|area| crate::app::layout::switched_popup_rects_in(area).1);
            if left_click && ok.is_some_and(|ok| ok.contains((mouse.column, mouse.row).into())) {
                self.switched_notice = None;
            }
            return false;
        }
        if self.show_help {
            return self.mouse_in_help(mouse);
        }
        // The views strip on the first row. `current_view` is `None` under
        // a popup or in an editor, so a click there never switches.
        if left_click
            && mouse.row == 0
            && self.context_menu.is_none()
            && !self.refs_filter_input()
            && !self.options_typing()
            && !self.repos_typing()
            && !self.reflog_typing()
            && !self.compare_typing()
            && self.current_view().is_some()
        {
            let width = Self::screen_area().map_or(u16::MAX, |area| area.width);
            if self.click_title(mouse.column, width) {
                return false;
            }
        }
        // The open menu takes the mouse before the popup under it: a press
        // on an entry must not move the cursor of the input behind it, nor
        // drop what is selected there (the entry may be about to copy it).
        if self.context_menu.is_some() {
            return self.mouse_on_context_menu(mouse);
        }
        // Popups: each takes its clicks itself, so none falls through to
        // the screen behind.
        if matches!(
            self.mode(),
            Mode::EditCommitMessage | Mode::EditCommitField | Mode::EditConflict | Mode::SquashMessage
        ) && self.mouse_in_editor_text(mouse)
        {
            return false;
        }
        if self.mouse_in_choice_input(mouse) || self.drag_in_search_field(mouse) {
            return false;
        }
        if left_click
            && matches!(
                self.mode(),
                Mode::EditCommitMessage | Mode::EditCommitField | Mode::EditConflict | Mode::SquashMessage
            )
        {
            return self.mouse_in_editor_buttons(mouse);
        }
        // A choice: its answers are for the keys (a stray click must not
        // pick one); a suggestion under its input only fills the input.
        if left_click && matches!(self.mode(), Mode::RefChoice) {
            self.click_offer(mouse.column, mouse.row);
            return false;
        }
        if click && matches!(self.mode(), Mode::Confirm(..)) {
            return self.mouse_in_confirm(mouse);
        }
        if left_click && matches!(self.mode(), Mode::Edit) {
            return self.mouse_in_edit(mouse);
        }
        if left_click && matches!(self.mode(), Mode::Search) {
            return self.mouse_in_search(mouse);
        }
        if right_click && let Some(handled) = self.mouse_right_click_menus(mouse) {
            return handled;
        }
        // A files pane that lists only the files a search found (`z`):
        // its rows are not those the view counts.
        let wheel = match mouse.kind {
            MouseEventKind::ScrollUp => -1,
            MouseEventKind::ScrollDown => 1,
            _ => 0,
        };
        // A selection that does not follow what scrolls: the wheel moves
        // the text under it.
        if wheel != 0 && self.selection_is_cells_only() {
            self.text_selection = None;
        }
        if self.mouse_in_filtered_files(mouse.column, mouse.row, left_click, wheel) {
            return false;
        }
        // The message editors: the wheel moves the cursor a line, and the
        // text follows it.
        let wheel_up = mouse.kind == MouseEventKind::ScrollUp;
        if (wheel_up || mouse.kind == MouseEventKind::ScrollDown)
            && matches!(
                self.mode(),
                Mode::SquashMessage | Mode::EditCommitField | Mode::EditConflict | Mode::EditCommitMessage
            )
            && let Some(editor) = self.multiline_editor_mut()
        {
            if wheel_up {
                editor.move_up();
            } else {
                editor.move_down();
            }
            return false;
        }
        // Any other popup: the mouse does nothing behind it.
        if self.popup_visible() {
            return false;
        }
        // A sideways wheel, or Shift with the wheel: the diff on screen
        // moves sideways.
        let sideways = match mouse.kind {
            MouseEventKind::ScrollLeft => Some(-1),
            MouseEventKind::ScrollRight => Some(1),
            MouseEventKind::ScrollUp if mouse.modifiers.contains(KeyModifiers::SHIFT) => Some(-1),
            MouseEventKind::ScrollDown if mouse.modifiers.contains(KeyModifiers::SHIFT) => Some(1),
            _ => None,
        };
        if let Some(direction) = sideways {
            if self.diff_on_screen() {
                self.shift_diff(direction * Self::DIFF_SIDEWAYS_STEP as isize);
            }
            return false;
        }
        // A press on a pane border starts a resize, not a text selection.
        if let Some(handled) = self.mouse_resize(mouse) {
            return handled;
        }
        if left_click && let Some(handled) = self.mouse_double_click_on_row(mouse) {
            return handled;
        }
        if let Some(handled) = self.mouse_text_selection(mouse) {
            return handled;
        }
        self.mouse_scroll_and_click(mouse)
    }

    /// A double click on a row of a list is the key of that list: `Enter`
    /// (open staging or a merge view, switch to a branch, change a
    /// setting), `p` on a stash (pop, which asks) and `Space` on a file in
    /// staging, where `Enter` would commit; on the row of a folder there
    /// `Enter`, which goes into it. On a plain commit `Enter` does nothing, so there the
    /// double click is left to the text selection. `None`: not a double click on the selected row, the
    /// click goes on as a single one.
    ///
    /// The first click has selected the row and given the list the focus,
    /// so the key acts on what is under the pointer. The undo view has its
    /// own (`mouse_in_undo`).
    fn mouse_double_click_on_row(&mut self, mouse: MouseEvent) -> Option<bool> {
        // The row of a framed list under the pointer, counted from the
        // first row of the list.
        let row_in = |rect: Rect, offset: usize| {
            Some(rect)
                .filter(|rect| Self::rect_contains(*rect, mouse.column, mouse.row))
                .and_then(|rect| crate::app::layout::undo_row_at(rect, mouse.row))
                .map(|row| offset + row)
        };
        let (selected_row_clicked, key) = match self.mode() {
            // Only where Enter does something: on a plain commit it does
            // nothing, and the double click stays the word under it.
            Mode::Normal => (
                self.commit_list_row_at(mouse.column, mouse.row)
                    .is_some_and(|row| self.list_state.selected() == Some(row))
                    && (self.working_tree_selected()
                        || match self.visible.get(self.list_state.selected().unwrap_or(0)) {
                            Some(VisibleRow::CollapsedBranch { .. }) => true,
                            Some(VisibleRow::Commit { idx, .. }) => self.commits[*idx].is_merge,
                            _ => false,
                        }),
                KeyCode::Enter,
            ),
            Mode::Staging => (
                self.staging.as_ref().zip(self.staging_regions()).is_some_and(
                    |(staging, (files, ..))| {
                        let row = row_in(files, staging.list_state.offset());
                        row.is_some() && row == staging.list_state.selected()
                    },
                ),
                // A folder is gone into, as Enter does; a file is staged.
                match self.staging.as_ref().and_then(|staging| staging.selected_file()) {
                    Some(file) if file.stage_state == crate::git::StageState::UntrackedDir => KeyCode::Enter,
                    // One in conflict is opened.
                    Some(_) if self.selected_conflict_file().is_some() => KeyCode::Enter,
                    _ => KeyCode::Char(' '),
                },
            ),
            Mode::Stash => (
                self.stash.as_ref().zip(self.stash_regions()).is_some_and(
                    |(stash, (list, ..))| {
                        let row = row_in(list, stash.list_state.offset());
                        row.is_some() && row == stash.list_state.selected()
                    },
                ),
                // The stash list has no Enter: pop is its main action,
                // and it asks first.
                KeyCode::Char('p'),
            ),
            Mode::Refs if !self.refs_filter_input() => (
                self.refs.as_ref().zip(self.refs_regions()).is_some_and(
                    |(refs, (list, ..))| {
                        Self::rect_contains(list, mouse.column, mouse.row)
                            && crate::app::layout::refs_row_at(list, mouse.row)
                                .map(|row| refs.list_state.offset() + row)
                                .is_some_and(|row| refs.list_state.selected() == Some(row))
                    },
                ),
                KeyCode::Enter,
            ),
            Mode::Options if !self.options_typing() => (
                self.options.as_ref().zip(self.options_regions()).is_some_and(
                    |(view, (list, ..))| {
                        let row = row_in(list, view.list_state.offset());
                        row.is_some() && row == view.list_state.selected()
                    },
                ),
                KeyCode::Enter,
            ),
            Mode::Repos if !self.repos_typing() => (
                self.repos.as_ref().zip(self.repos_regions()).is_some_and(|(view, (list, ..))| {
                    let row = row_in(list, view.list_state.offset());
                    row.is_some() && row == view.list_state.selected()
                }),
                KeyCode::Enter,
            ),
            Mode::Reflog if !self.reflog_typing() => (
                self.reflog.as_ref().zip(self.reflog_regions()).is_some_and(|(view, (list, ..))| {
                    let row = row_in(list, view.list_state.offset());
                    row.is_some() && row == view.list_state.selected()
                }),
                KeyCode::Enter,
            ),
            // A side is taken; on the result, its text is edited.
            Mode::Conflict => {
                let (conflict, side) = self.conflict_at(mouse.column, mouse.row)?;
                let chosen = self.conflict.as_ref().is_some_and(|view| {
                    view.current == conflict && side.is_none_or(|side| side == view.side)
                });
                (chosen, if side.is_some() { KeyCode::Char(' ') } else { KeyCode::Enter })
            }
            // Enter: the changes of this commit only, or of all again.
            Mode::Compare if !self.compare_typing() => (
                self.compare.as_ref().zip(self.compare_regions()).is_some_and(|(view, (commits, ..))| {
                    let row = row_in(commits, view.side.preview_scroll);
                    row.is_some_and(|row| row == view.side.side.selected && row < view.side.preview.len())
                }),
                KeyCode::Enter,
            ),
            // Enter asks to undo the entry.
            Mode::UndoList => (
                self.undo_view.as_ref().zip(self.undo_regions()).is_some_and(|(view, (list, ..))| {
                    let row = row_in(list, view.list_state.offset());
                    row.is_some() && row == view.list_state.selected()
                }),
                KeyCode::Enter,
            ),
            _ => return None,
        };
        let now = Instant::now();
        let double_click = selected_row_clicked
            && self.last_left_click.is_some_and(|(last, column, row)| {
                now.duration_since(last) <= DOUBLE_CLICK_INTERVAL
                    && row == mouse.row
                    && column.abs_diff(mouse.column) <= 1
            });
        if !double_click {
            // The click is remembered by `mouse_text_selection`, which
            // runs after this in every view that has a list here.
            return None;
        }
        // Forget the click, so a third one does not press the key again.
        self.last_left_click = None;
        self.text_selection = None;
        Some(self.handle_key(KeyEvent::new(key, KeyModifiers::NONE)))
    }

    // ── App impl: popups and menus ───────────────────────────────────────

    /// Help overlay: [X]/[ OK ]/outside close, the wheel scrolls the text;
    /// everything else is inert.
    fn mouse_in_help(&mut self, mouse: MouseEvent) -> bool {
        let click = matches!(mouse.kind, MouseEventKind::Down(_));
        if self.show_help {
            match mouse.kind {
                MouseEventKind::ScrollUp => self.wheel_help(true),
                MouseEventKind::ScrollDown => self.wheel_help(false),
                _ => {}
            }
            if click {
                match self.help_popup_rect() {
                    Some(popup) if Self::rect_contains(popup, mouse.column, mouse.row) => {
                        // Inside: only the close controls act.
                        let on_close = Self::rect_contains(
                            crate::app::layout::help_close_rect(popup),
                            mouse.column,
                            mouse.row,
                        ) || Self::rect_contains(
                            crate::app::layout::help_ok_rect(popup),
                            mouse.column,
                            mouse.row,
                        );
                        if on_close {
                            self.close_help();
                        } else if mouse.kind == MouseEventKind::Down(MouseButton::Left)
                            && self.help_results().is_some()
                        {
                            self.click_in_help_results(mouse, popup);
                        }
                    }
                    _ => self.close_help(), // outside (or no rect): close
                }
            }
            return false;
        }
        false
    }

    /// A click on a result of the search selects it, a double click is
    /// Enter.
    fn click_in_help_results(&mut self, mouse: MouseEvent, popup: Rect) {
        let pane = crate::app::layout::help_text_pane(popup);
        if mouse.row <= pane.y || mouse.row + 1 >= pane.bottom() {
            return;
        }
        let now = Instant::now();
        let double_click = self.last_left_click.take().is_some_and(|(last, column, row)| {
            now.duration_since(last) <= DOUBLE_CLICK_INTERVAL
                && row == mouse.row
                && column.abs_diff(mouse.column) <= 1
        });
        if self.click_help_result(usize::from(mouse.row - pane.y - 1)) {
            match double_click {
                true => self.open_help_result(),
                false => self.last_left_click = Some((now, mouse.column, mouse.row)),
            }
        }
    }

    /// The text of a message editor: a click puts the cursor there (with
    /// Shift it selects up to there), a drag selects, a second click on
    /// the same cell selects the word, a third the line, a fourth all.
    /// `false`: the event is not for the text.
    fn mouse_in_editor_text(&mut self, mouse: MouseEvent) -> bool {
        let pressed = mouse.kind == MouseEventKind::Down(MouseButton::Left);
        let dragged = mouse.kind == MouseEventKind::Drag(MouseButton::Left);
        let inside = (self.editor_text_area())
            .is_some_and(|area| Self::rect_contains(area, mouse.column, mouse.row));
        // A drag goes on beside the text; a press must be on it.
        if !(dragged || (pressed && inside)) {
            return false;
        }
        let Some((line, col)) = self.editor_position_at(mouse.column, mouse.row) else {
            return false;
        };
        let now = Instant::now();
        let again = pressed
            && self.last_left_click.is_some_and(|(last, column, row)| {
                now.duration_since(last) <= DOUBLE_CLICK_INTERVAL && (column, row) == (mouse.column, mouse.row)
            });
        if pressed {
            self.last_left_click = Some((now, mouse.column, mouse.row));
            self.editor_clicks = if again { self.editor_clicks + 1 } else { 1 };
        }
        let clicks = self.editor_clicks;
        let shift = mouse.modifiers.contains(KeyModifiers::SHIFT);
        let Some(editor) = self.multiline_editor_mut() else {
            return false;
        };
        editor.pending = None;
        match (pressed, clicks) {
            (true, 2) => editor.select_word_at(line, col),
            (true, 3) => editor.select_line(line),
            (true, 4..) => editor.select_all(),
            _ => {
                // The press before a drag left the cursor where it starts.
                if dragged || shift {
                    editor.anchor.get_or_insert((editor.cursor_line, editor.cursor_col));
                } else {
                    editor.anchor = None;
                }
                (editor.cursor_line, editor.cursor_col) = (line, col);
                editor.clamp_col();
            }
        }
        true
    }

    /// The character of a field of the search popup at a screen column,
    /// through the layout the field is drawn with.
    fn search_char_pos_at(&self, field: crate::app::SearchField, column: u16) -> Option<usize> {
        let popup = self.search_popup_rect()?;
        let was_active = self.search.field == field;
        let value_len = self.search.value(field).chars().count();
        let multi = crate::app::features::search::SearchState::multi_value_separator(field).is_some();
        let layout = crate::app::layout::layout_field_line(
            popup.width.saturating_sub(4),
            value_len,
            was_active.then(|| self.search.cursor.min(value_len)),
            multi && was_active,
            true,
            16,
        );
        Some(crate::app::layout::char_pos_at(layout, value_len, column.saturating_sub(popup.x + 2)))
    }

    /// Search popup: a drag over the field being typed in selects from
    /// where it was pressed. The dates have no selection (a mask types
    /// them). `false`: not such a drag.
    fn drag_in_search_field(&mut self, mouse: MouseEvent) -> bool {
        use crate::app::SearchField;
        let field = self.search.field;
        if mouse.kind != MouseEventKind::Drag(MouseButton::Left)
            || !matches!(self.mode(), Mode::Search)
            || matches!(field, SearchField::DateFrom | SearchField::DateTo)
            || !matches!(
                self.search_popup_hit(mouse.column, mouse.row),
                Some(crate::app::layout::SearchPopupHit::Field(index)) if SearchField::ALL[index] == field
            )
        {
            return false;
        }
        let Some(position) = self.search_char_pos_at(field, mouse.column) else {
            return false;
        };
        self.search.select_all = false;
        self.input_anchor.get_or_insert(self.search.cursor);
        self.search.cursor = position;
        true
    }

    /// Choice popup, the input: a press puts the cursor there (with Shift
    /// it selects up to there), a drag selects, a second press on the same
    /// cell selects all of it. `false`: the event is not for the input.
    fn mouse_in_choice_input(&mut self, mouse: MouseEvent) -> bool {
        let pressed = mouse.kind == MouseEventKind::Down(MouseButton::Left);
        let dragged = mouse.kind == MouseEventKind::Drag(MouseButton::Left);
        if !(pressed || dragged) || !matches!(self.mode(), Mode::RefChoice) {
            return false;
        }
        let Some(area) = Self::screen_area() else {
            return false;
        };
        let Some(choice) = self.ref_choice.as_mut() else {
            return false;
        };
        let Some((label, text)) = choice.input.as_ref() else {
            return false;
        };
        // As `render_choice_popup` draws it: border, blank, the question
        // and its blank, then "  label: " and the text.
        let popup = crate::app::layout::choice_popup_rect_in(choice, area);
        let question = choice.lines.len() + usize::from(!choice.lines.is_empty());
        let row = popup.y + 2 + question as u16;
        let label_width = label.chars().count() + 4;
        let text_x = popup.x + 1 + label_width as u16;
        let room = usize::from(popup.width).saturating_sub(2 + label_width + 1);
        let on_input = mouse.row == row && mouse.column >= text_x && mouse.column + 1 < popup.right();
        // A drag goes on beside the input, when it was pressed on it.
        let started_here = self.last_left_click.is_some_and(|(_, _, pressed_row)| pressed_row == row);
        if !(pressed && on_input || dragged && started_here) {
            if pressed {
                self.last_left_click = None;
            }
            return false;
        }
        let length = text.chars().count();
        let (_, at) = crate::app::editor::line::window(text, choice.cursor, room);
        let start = choice.cursor.min(length) - at;
        let position = (start + usize::from(mouse.column.saturating_sub(text_x))).min(length);
        let now = Instant::now();
        let again = pressed
            && self.last_left_click.is_some_and(|(last, column, row)| {
                now.duration_since(last) <= DOUBLE_CLICK_INTERVAL && (column, row) == (mouse.column, mouse.row)
            });
        if pressed {
            self.last_left_click = Some((now, mouse.column, mouse.row));
        }
        if again {
            (self.input_anchor, choice.cursor) = (Some(0), length);
            return true;
        }
        if dragged || mouse.modifiers.contains(KeyModifiers::SHIFT) {
            self.input_anchor.get_or_insert(choice.cursor.min(length));
        } else {
            self.input_anchor = None;
        }
        choice.cursor = position;
        true
    }

    /// Multiline editor popups: Save/Cancel buttons, outside = escape.
    fn mouse_in_editor_buttons(&mut self, mouse: MouseEvent) -> bool {
        let left_click = mouse.kind == MouseEventKind::Down(MouseButton::Left);
        if left_click && self.click_offer(mouse.column, mouse.row) {
            return false;
        }
        if left_click && let Some((popup, save, cancel)) = self.multiline_editor_button_rects() {
            // A click on a button highlights it and presses it, as Enter
            // on the highlighted button would.
            if Self::rect_contains(save, mouse.column, mouse.row) {
                self.editor_save_selected = true;
                return self.activate_multiline_editor_action();
            }
            if Self::rect_contains(cancel, mouse.column, mouse.row) {
                // Same as choosing Cancel by key: asks when the text changed.
                self.editor_save_selected = false;
                return self.activate_multiline_editor_action();
            }
            if !Self::rect_contains(popup, mouse.column, mouse.row) {
                self.escape_multiline_editor();
                return false;
            }
            return false;
        }
        false
    }

    /// Confirm dialog: Yes/No buttons, outside = Esc.
    fn mouse_in_confirm(&mut self, mouse: MouseEvent) -> bool {
        let click = matches!(mouse.kind, MouseEventKind::Down(_));
        let left_click = mouse.kind == MouseEventKind::Down(MouseButton::Left);
        if click && matches!(self.mode(), Mode::Confirm(..)) {
            if let Some((popup, yes, no)) = self.confirm_popup_button_rects() {
                // A button: highlight it, then answer as Enter does. Only
                // the left button presses; any button outside is Esc.
                if left_click && Self::rect_contains(yes, mouse.column, mouse.row) {
                    if let Mode::Confirm(_, selected) = self.nav.mode_mut() {
                        *selected = true;
                    }
                    return self.handle_confirm(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
                }
                if left_click && Self::rect_contains(no, mouse.column, mouse.row) {
                    if let Mode::Confirm(_, selected) = self.nav.mode_mut() {
                        *selected = false;
                    }
                    return self.handle_confirm(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
                }
                if !Self::rect_contains(popup, mouse.column, mouse.row) {
                    return self.handle_confirm(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
                }
            }
            return false;
        }
        false
    }

    /// Edit popup: click outside cancels.
    fn mouse_in_edit(&mut self, mouse: MouseEvent) -> bool {
        let left_click = mouse.kind == MouseEventKind::Down(MouseButton::Left);
        if left_click && matches!(self.mode(), Mode::Edit) {
            if self
                .edit_popup_rect()
                .map(|popup| Self::rect_contains(popup, mouse.column, mouse.row))
                != Some(true)
            {
                self.cancel_edit();
            }
            return false;
        }
        false
    }

    /// Search popup: outside cancels; inside resolves pixels (char pos,
    /// double-click) and delegates semantics to apply_search_popup_hit.
    fn mouse_in_search(&mut self, mouse: MouseEvent) -> bool {
        let left_click = mouse.kind == MouseEventKind::Down(MouseButton::Left);
        if left_click && matches!(self.mode(), Mode::Search) {
            if self
                .search_popup_rect()
                .map(|popup| Self::rect_contains(popup, mouse.column, mouse.row))
                != Some(true)
            {
                self.cancel_search();
                return false;
            }
            // Activate on press only; the matching release must not re-fire.
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
                && let Some(hit) = self.search_popup_hit(mouse.column, mouse.row)
            {
                use crate::app::layout::SearchPopupHit;
                // Pixel work stays here: double-click detection and mapping
                // the click column to a char position through the SAME layout
                // the renderer used. Semantics live in apply_search_popup_hit
                // (deterministic, tested without a terminal).
                let popup = self.search_popup_rect();
                let inner_width = popup.map(|p| p.width.saturating_sub(4)).unwrap_or(0);
                let mut clicked_char_pos = None;
                let mut double_click = false;
                if let SearchPopupHit::Field(index) = hit {
                    let field = crate::app::SearchField::ALL[index];
                    let now = Instant::now();
                    // Double-click on the already-focused field selects its
                    // whole value (Backspace then clears it).
                    double_click = self.search.field == field
                        && self.last_left_click.is_some_and(|(last, column, row)| {
                            now.duration_since(last) <= DOUBLE_CLICK_INTERVAL
                                && row == mouse.row
                                && column.abs_diff(mouse.column) <= 1
                        });
                    self.last_left_click = Some((now, mouse.column, mouse.row));
                    clicked_char_pos = self.search_char_pos_at(field, mouse.column);
                }
                // Shift + click in the field being typed in selects from
                // the cursor up to there; any other click selects nothing.
                let extends = mouse.modifiers.contains(KeyModifiers::SHIFT)
                    && matches!(hit, SearchPopupHit::Field(index) if crate::app::SearchField::ALL[index] == self.search.field);
                let from = self.input_anchor.unwrap_or(self.search.cursor);
                self.apply_search_popup_hit(hit, clicked_char_pos, double_click, inner_width);
                self.input_anchor = extends.then_some(from);
            }
            return false;
        }
        false
    }

    /// Open context menu: item click executes, elsewhere closes.
    fn mouse_on_context_menu(&mut self, mouse: MouseEvent) -> bool {
        let click = matches!(mouse.kind, MouseEventKind::Down(_));
        // The wheel moves the cursor, and with it a menu that is cut.
        if let Some(menu) = self.context_menu.as_mut() {
            let last = menu.actions.len().saturating_sub(1);
            match mouse.kind {
                MouseEventKind::ScrollUp => menu.selected = menu.selected.saturating_sub(1),
                MouseEventKind::ScrollDown => menu.selected = (menu.selected + 1).min(last),
                _ => {}
            }
        }
        if self.context_menu.is_some() {
            let menu_rect = self.context_menu_rect();
            // The release counts too: press on the row, hold, let go on
            // an item.
            let menu_left_click = matches!(
                mouse.kind,
                MouseEventKind::Down(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left)
            );
            if click || menu_left_click {
                let inside = menu_rect
                    .map(|rect| Self::rect_contains(rect, mouse.column, mouse.row))
                    .unwrap_or(false);
                // Inside the border, where the items are.
                let item_clicked = menu_rect.is_some_and(|rect| {
                    mouse.row > rect.y
                        && mouse.row < rect.bottom().saturating_sub(1)
                        && mouse.column > rect.x
                        && mouse.column < rect.right().saturating_sub(1)
                });
                if menu_left_click && inside && item_clicked {
                    if let Some(rect) = menu_rect
                        && let Some(menu) = self.context_menu.as_mut()
                    {
                        let item_row = mouse.row.saturating_sub(rect.y.saturating_add(1)) as usize
                            + menu.first_row(usize::from(rect.height.saturating_sub(2)));
                        // A separator row is no item: the menu stays open.
                        if let Some(action_index) = menu.action_index_at_content_row(item_row) {
                            menu.selected = action_index;
                            self.execute_context_menu_action();
                        }
                    }
                } else {
                    self.context_menu = None;
                }
            }
            return false;
        }
        false
    }

    /// Right-click menu launchers (commit row, commit info, selection,
    /// paste targets). `None` = no menu fits this spot, fall through.
    fn mouse_right_click_menus(&mut self, mouse: MouseEvent) -> Option<bool> {
        let right_click = mouse.kind == MouseEventKind::Down(MouseButton::Right);
        if right_click
            && matches!(self.mode(), Mode::Normal)
            && let Some(commit_idx) = self.commit_list_commit_at(mouse.column, mouse.row)
        {
            self.select_commit_idx(commit_idx);
            self.commit_diff_scroll = 0;
            self.commit_diff_info_scroll = 0;
            self.schedule_selected_stats_load();
            // Same menu as the keyboard path (`.`): ONE source for the
            // commit-row actions, so the two menus can never drift apart.
            // The menu names the pull request of the merge.
            self.merge_point_of(commit_idx);
            let actions = self.commit_list_context_actions();
            self.open_context_menu(mouse.column, mouse.row, actions);
            return Some(false);
        }

        // A commit of the commits pane (branches, tags, compare): the
        // click selects it, the menu is about it.
        if right_click
            && let Some(commits_rect) = match self.mode() {
                Mode::Refs => self.refs_regions().map(|(_, commits, ..)| commits),
                Mode::Compare if !self.compare_typing() => self.compare_regions().map(|(commits, ..)| commits),
                _ => None,
            }
            && Self::rect_contains(commits_rect, mouse.column, mouse.row)
            && let Some(row) = crate::app::layout::refs_commit_row_at(commits_rect, mouse.row)
            && let Some(refs) = self.side_refs_mut()
            && refs.preview_scroll + row < refs.preview.len()
        {
            refs.side.focus = crate::app::features::refs::RefsFocus::Commits;
            refs.side.selected = refs.preview_scroll + row;
            self.open_pane_commit_menu(mouse.column, mouse.row);
            return Some(false);
        }

        // Repositories view: the menu of the row, of the commit or of
        // the Details pane under the click; a click on a row or a commit
        // selects it first. Its Files column and its patch have the
        // menus of every view, below.
        if right_click && matches!(self.mode(), Mode::Repos) && self.right_click_in_repos(mouse.column, mouse.row) {
            return Some(false);
        }

        // Options view: the menu of the setting under the click, which
        // is selected first; in the About pane, of the one it explains.
        // Not while a value or the filter is typed: paste is offered then.
        if right_click && matches!(self.mode(), Mode::Options) && !self.options_typing() {
            self.right_click_in_options(mouse);
            return Some(false);
        }
        // The debugger: its menu, wherever the click is.
        if right_click && matches!(self.mode(), Mode::Debugger) && !self.debug_log_typing() {
            self.open_debugger_menu(mouse.column, mouse.row);
            return Some(false);
        }

        // Conflict editor: its menu, about the side under the click.
        if right_click && matches!(self.mode(), Mode::Conflict) {
            if let Some((conflict, side)) = self.conflict_at(mouse.column, mouse.row)
                && let Some(view) = self.conflict.as_mut()
            {
                view.current = conflict;
                view.side = side.unwrap_or(view.side);
            }
            if self.conflict.as_ref().is_some_and(|view| view.explained.is_none()) {
                self.open_conflict_menu(mouse.column, mouse.row);
            }
            return Some(false);
        }

        // Reflog view: the menu of the entry under the click, which is
        // selected first.
        if right_click
            && matches!(self.mode(), Mode::Reflog)
            && !self.reflog_typing()
            && let Some((list, ..)) = self.reflog_regions()
            && Self::rect_contains(list, mouse.column, mouse.row)
        {
            if let Some(row) = crate::app::layout::undo_row_at(list, mouse.row)
                && let Some(view) = self.reflog.as_mut()
            {
                view.select_row(view.list_state.offset() + row);
            }
            self.open_reflog_menu(mouse.column, mouse.row);
            return Some(false);
        }

        // A files pane, in any view: the menu of the file under the
        // click (the pick stays where it is), and the search of the pane.
        if right_click
            && let Some(pane) = self.files_pane()
            && Self::rect_contains(pane.rect, mouse.column, mouse.row)
        {
            let row = pane.row_at(&self.diff_look.file_find, mouse.row);
            self.open_file_menu(mouse.column, mouse.row, row);
            return Some(false);
        }

        // A diff pane, in any view: its search, the line under the click,
        // and in the commit list the copy actions of the commit it shows.
        if right_click
            && let Some(pane) = self.diff_pane_rect()
            && Self::rect_contains(pane, mouse.column, mouse.row)
        {
            // Its menu is about the hunk under the click.
            if matches!(self.mode(), Mode::Staging) {
                self.click_in_staging_diff(mouse.row, true);
            }
            let row = usize::from(mouse.row.saturating_sub(pane.y + 1));
            self.open_diff_menu(mouse.column, mouse.row, row, None);
            return Some(false);
        }

        // The list and the Details pane of the Stashes, Undo, Branches
        // and tags and Reflog views (their other panes are taken above).
        if right_click && self.right_click_in_list_or_details(mouse) {
            return Some(false);
        }

        // A pane that shows the selected commit: the copy actions.
        if right_click && self.is_commit_context_position(mouse.column, mouse.row) {
            self.open_context_menu(mouse.column, mouse.row, Self::commit_copy_context_actions());
            return Some(false);
        }

        if right_click
            && self
                .text_selection
                .as_ref()
                .is_some_and(|selection| !selection.text.trim().is_empty())
        {
            // No actions of its own: `open_context_menu` puts "copy
            // selection" first whenever text is selected.
            self.open_context_menu(mouse.column, mouse.row, Vec::new());
            return Some(false);
        }

        // Where text is typed: offer to copy what is selected there, the
        // whole text of a message editor, and to paste.
        if right_click && self.can_paste_here() {
            let mut actions = Vec::new();
            if self.typed_selection().is_some() {
                actions.push(ContextMenuAction::CopySelection);
            }
            if self.typed_editor().is_some_and(|editor| !editor.text().is_empty()) {
                actions.push(ContextMenuAction::CopyWholeText);
            }
            actions.push(ContextMenuAction::PasteClipboard);
            self.open_context_menu(mouse.column, mouse.row, actions);
            return Some(false);
        }
        None
    }

    // ── App impl: resizing panes ─────────────────────────────────────────

    /// Pane resizing: press on a border starts a drag, drag moves the split,
    /// release ends it. None = not a resize event, fall through.
    fn mouse_resize(&mut self, mouse: MouseEvent) -> Option<bool> {
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let target = self.resize_target_at(mouse.column, mouse.row)?;
                self.resize_drag = Some(target);
                Some(false)
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                let target = self.resize_drag?;
                self.apply_resize(target, mouse.column, mouse.row);
                Some(false)
            }
            MouseEventKind::Up(MouseButton::Left) if self.resize_drag.is_some() => {
                self.resize_drag = None;
                // Logged once, at the end of the drag, not for every cell.
                tracing::info!(
                    "panes resized: list {}%, info {}%, files {}%, details {} rows",
                    self.splits.list_pct,
                    self.splits.diff_info_pct,
                    self.splits.files_pct,
                    self.splits.details_height
                );
                Some(false)
            }
            _ => None,
        }
    }

    /// The border under the cursor, if any (±1 cell on the shared edge).
    fn resize_target_at(&self, column: u16, row: u16) -> Option<ResizeTarget> {
        // The border between a list and the pane beside it, on the rows
        // of the list; nothing when that pane is hidden.
        let beside = |list: Rect, pane: Rect| {
            pane.width > 0
                && row >= list.y
                && row < list.bottom()
                && (column == pane.x || column + 1 == pane.x)
        };
        // The border between a Files column and its patch, in the views
        // whose Changes pane is beside a list.
        let files_patch = || {
            self.files_patch_regions().is_some_and(|(files, _)| {
                row > files.y
                    && row < files.bottom()
                    && (column == files.right() || column + 1 == files.right())
            })
        };
        match self.mode() {
            // Squash and move are the commit list with marks on it.
            Mode::Normal | Mode::Squash | Mode::Move => {
                if self.show_commit_diff {
                    let (_, diff_rect) = self.commit_list_regions()?;
                    if row >= diff_rect.y
                        && row < diff_rect.bottom()
                        && (column == diff_rect.x || column + 1 == diff_rect.x)
                    {
                        return Some(ResizeTarget::ListDiff);
                    }
                    // The info pane's bottom edge runs over the Files column
                    // and the patch pane alike.
                    if let Some((_, patch_rect)) = self.commit_diff_regions()
                        && column >= diff_rect.x
                        && column < diff_rect.right()
                        && (row == patch_rect.y || row + 1 == patch_rect.y)
                    {
                        return Some(ResizeTarget::InfoPatch);
                    }
                    if let Some(files_rect) = self.commit_files_region()
                        && row > files_rect.y
                        && row < files_rect.bottom()
                        && (column == files_rect.right() || column + 1 == files_rect.right())
                    {
                        return Some(ResizeTarget::FilesPatch);
                    }
                }
                // The top border of the details, over the whole width.
                let details = self.commit_details_region()?;
                (row == details.y).then_some(ResizeTarget::DetailsTop)
            }
            Mode::Staging => {
                let (list, diff, _) = self.staging_regions()?;
                beside(list, diff).then_some(ResizeTarget::ListDiff)
            }
            Mode::Stash | Mode::Reflog => {
                let (list, diff, details) = match self.mode() {
                    Mode::Reflog => self.reflog_regions()?,
                    _ => self.stash_regions()?,
                };
                if beside(list, diff) {
                    return Some(ResizeTarget::ListDiff);
                }
                if files_patch() {
                    return Some(ResizeTarget::FilesPatch);
                }
                (row == details.y).then_some(ResizeTarget::DetailsTop)
            }
            Mode::UndoList => {
                let (list, changes, details) = self.undo_regions()?;
                if beside(list, changes) {
                    return Some(ResizeTarget::ListDiff);
                }
                if files_patch() {
                    return Some(ResizeTarget::FilesPatch);
                }
                (row == details.y).then_some(ResizeTarget::DetailsTop)
            }
            Mode::Compare => {
                let (commits, changes, details) = self.compare_regions()?;
                if beside(commits, changes) {
                    return Some(ResizeTarget::ListDiff);
                }
                if files_patch() {
                    return Some(ResizeTarget::FilesPatch);
                }
                (row == details.y).then_some(ResizeTarget::DetailsTop)
            }
            Mode::Options => {
                let (list, about, _) = self.options_regions()?;
                beside(list, about).then_some(ResizeTarget::ListDiff)
            }
            Mode::Refs | Mode::Repos => {
                let (list, commits, changes, details) = match self.mode() {
                    Mode::Repos => self.repos_regions()?,
                    _ => self.refs_regions()?,
                };
                if beside(list, commits) {
                    return Some(ResizeTarget::ListDiff);
                }
                // Between the commits and the changes under them.
                if commits.width > 0
                    && column > commits.x
                    && column < commits.right()
                    && (row == changes.y || row + 1 == changes.y)
                {
                    return Some(ResizeTarget::InfoPatch);
                }
                if files_patch() {
                    return Some(ResizeTarget::FilesPatch);
                }
                (row == details.y).then_some(ResizeTarget::DetailsTop)
            }
            _ => None,
        }
    }

    /// Move the dragged split to the cursor. Stored as percentages of the
    /// live band, so the layout restores sensibly at any terminal size.
    fn apply_resize(&mut self, target: ResizeTarget, column: u16, row: u16) {
        let Some(area) = Self::screen_area() else {
            return;
        };
        // One width of the Files column for every view that has one.
        if matches!(target, ResizeTarget::FilesPatch) {
            if let Some(pane) = self.files_patch_pane() {
                self.splits.files_pct =
                    (u32::from(column.saturating_sub(pane.x)) * 100 / u32::from(pane.width)) as u16;
                self.splits = self.splits.clamped();
            }
            return;
        }
        // Every view but the commit list keeps sizes of its own.
        let own = match self.mode() {
            Mode::Staging => Some(&mut self.splits.staging),
            Mode::Stash => Some(&mut self.splits.stashes),
            Mode::Refs => Some(&mut self.splits.refs),
            Mode::UndoList => Some(&mut self.splits.undo),
            Mode::Options => Some(&mut self.splits.options),
            Mode::Repos => Some(&mut self.splits.repos),
            Mode::Reflog => Some(&mut self.splits.reflog),
            Mode::Compare => Some(&mut self.splits.compare),
            _ => None,
        };
        if let Some(sizes) = own {
            // The band between the title row and the details.
            let band = area.height.saturating_sub(2 + sizes.details_height);
            match target {
                ResizeTarget::ListDiff if area.width > 0 => {
                    sizes.list_pct = (u32::from(column) * 100 / u32::from(area.width)) as u16;
                }
                ResizeTarget::InfoPatch if band > 0 => {
                    sizes.top_pct =
                        (u32::from(row.saturating_sub(1)) * 100 / u32::from(band)) as u16;
                }
                ResizeTarget::DetailsTop => {
                    sizes.details_height = area.height.saturating_sub(1).saturating_sub(row);
                }
                _ => {}
            }
            // `clamped` keeps every pane at a usable size.
            self.splits = self.splits.clamped();
            return;
        }
        // The commit list (also under squash and move).
        match target {
            ResizeTarget::ListDiff => {
                if area.width > 0 {
                    self.splits.list_pct = (u32::from(column) * 100 / u32::from(area.width)) as u16;
                }
            }
            ResizeTarget::InfoPatch => {
                // The diff column spans the same rows as the list pane.
                if let Some((list_rect, _)) = self.commit_list_regions()
                    && list_rect.height > 0
                {
                    self.splits.diff_info_pct = (u32::from(row.saturating_sub(list_rect.y)) * 100
                        / u32::from(list_rect.height))
                        as u16;
                }
            }
            // Done above, for every view.
            ResizeTarget::FilesPatch => {}
            ResizeTarget::DetailsTop => {
                // Details footer runs down to the status bar (last row).
                self.splits.details_height = area.height.saturating_sub(1).saturating_sub(row);
            }
        }
        self.splits = self.splits.clamped();
    }

    // ── App impl: selecting text ─────────────────────────────────────────

    /// Text selection: double-click word/line/panel ladder, drag selection.
    /// None = not handled here, fall through to mode dispatch.
    ///
    /// Only the cells are set here. The text is read from what is drawn, by
    /// the renderer, which also carries out the one-shot requests
    /// (`select_word`, `expand_next_word`, …) set on the ladder.
    fn mouse_text_selection(&mut self, mouse: MouseEvent) -> Option<bool> {
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left)
                if matches!(self.mode(), Mode::Normal | Mode::Staging) || self.selection_is_cells_only() =>
            {
                let now = Instant::now();
                let double_click = self.last_left_click.is_some_and(|(last, column, row)| {
                    now.duration_since(last) <= DOUBLE_CLICK_INTERVAL
                        && row == mouse.row
                        && column.abs_diff(mouse.column) <= 1
                });
                self.last_left_click = Some((now, mouse.column, mouse.row));
                let selection_contains_click = self.selection_contains(mouse.column, mouse.row);
                // Another double click on what is already selected: one
                // step up the ladder. Level 1 is the word, 2 the next word
                // too, 3 the rest of the row, 4 the rest of the pane, 5 the
                // whole pane.
                if double_click && selection_contains_click {
                    // Steps 4 and 5 reach past what is on screen, so their
                    // text is taken from the pane's content, not the cells.
                    let select_all_text = self.text_selection.as_ref().and_then(|selection| {
                        match selection.word_selection_level {
                            3 => self.text_selection_panel_text_from(selection),
                            4 => self.text_selection_panel_text(mouse.column, mouse.row),
                            _ => None,
                        }
                    });
                    if let Some(selection) = self.text_selection.as_mut() {
                        match selection.word_selection_level {
                            1 => {
                                selection.expand_next_word = true;
                                selection.word_selection_level = 2;
                            }
                            2 => {
                                selection.extend_to_row_end = true;
                                selection.word_selection_level = 3;
                            }
                            3 => {
                                selection.extend_to_panel_end = true;
                                selection.all_panel_text = select_all_text;
                                selection.word_selection_level = 4;
                            }
                            4 => {
                                selection.select_all_panel = true;
                                selection.all_panel_text = select_all_text;
                                selection.word_selection_level = 5;
                            }
                            _ => {}
                        }
                    }
                    self.text_selection_drag_start = None;
                    return Some(false);
                }

                // A first double click: the word under it (level 1).
                if double_click {
                    let (panel_start_column, panel_start_row, panel_end_column, panel_end_row) =
                        self.text_selection_panel_bounds(mouse.column, mouse.row)
                            .unwrap_or((mouse.column, mouse.row, mouse.column, mouse.row));
                    self.text_selection = Some(TextSelection {
                        start_column: mouse.column,
                        start_row: mouse.row,
                        end_column: mouse.column,
                        end_row: mouse.row,
                        text: String::new(),
                        select_word: true,
                        expand_next_word: false,
                        extend_to_row_end: false,
                        extend_to_panel_end: false,
                        select_all_panel: false,
                        word_selection_level: 1,
                        panel_start_column,
                        panel_start_row,
                        panel_end_column,
                        panel_end_row,
                        all_panel_text: None,
                    });
                    self.text_selection_drag_start = None;
                    return Some(false);
                }

                // A single click on the selection keeps it (it may be the
                // first half of a double click).
                if selection_contains_click {
                    self.text_selection_drag_start = None;
                    return Some(false);
                }

                // A press elsewhere drops the selection and may start a
                // drag. Not handled yet: the mode still gets the click.
                self.text_selection = None;
                self.text_selection_drag_start = Some((mouse.column, mouse.row));
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                // The selection starts with the first cell the drag leaves
                // the press on; its pane is the one the press was in.
                if let Some((start_column, start_row)) = self.text_selection_drag_start
                    && (start_column != mouse.column || start_row != mouse.row)
                {
                    let (panel_start_column, panel_start_row, panel_end_column, panel_end_row) =
                        self.text_selection_panel_bounds(start_column, start_row)
                            .unwrap_or((start_column, start_row, start_column, start_row));
                    let selection = self.text_selection.get_or_insert_with(|| TextSelection {
                        start_column,
                        start_row,
                        end_column: mouse.column,
                        end_row: mouse.row,
                        text: String::new(),
                        select_word: false,
                        expand_next_word: false,
                        extend_to_row_end: false,
                        extend_to_panel_end: false,
                        select_all_panel: false,
                        word_selection_level: 0,
                        panel_start_column,
                        panel_start_row,
                        panel_end_column,
                        panel_end_row,
                        all_panel_text: None,
                    });
                    selection.end_column = mouse.column;
                    selection.end_row = mouse.row;
                    return Some(false);
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                if self.text_selection_drag_start.take().is_some()
                    && let Some(selection) = self.text_selection.as_mut()
                {
                    selection.end_column = mouse.column;
                    selection.end_row = mouse.row;
                    return Some(false);
                }
            }
            _ => {}
        }
        None
    }

    // ── App impl: wheel and clicks per mode ──────────────────────────────

    /// Mode-aware scroll + click dispatch (list, staging, editors, diff).
    /// Never quits: always `false`.
    fn mouse_scroll_and_click(&mut self, mouse: MouseEvent) -> bool {
        let up = mouse.kind == MouseEventKind::ScrollUp;
        let down = mouse.kind == MouseEventKind::ScrollDown;
        // Clone to drop the borrow on the navigator before mutating other fields.
        match self.mode().clone() {
            Mode::Debugger => {
                if up {
                    self.event_bus.scroll_up();
                } else if down {
                    self.event_bus.scroll_down();
                }
            }
            Mode::Staging | Mode::EditCommitMessage => self.mouse_in_staging(mouse),
            Mode::Stash => self.mouse_in_stash(mouse),
            Mode::Refs => self.mouse_in_refs(mouse),
            // Keys only: a stray click must not pick an answer.
            Mode::RefChoice => {}
            Mode::UndoList => self.mouse_in_undo(mouse),
            Mode::Options => self.mouse_in_options(mouse),
            Mode::Repos => self.mouse_in_repos(mouse),
            Mode::Reflog => self.mouse_in_reflog(mouse),
            Mode::Compare => self.mouse_in_compare(mouse),
            Mode::Conflict => self.mouse_in_conflict(mouse),
            // The commit list, also under squash and move.
            _ => self.mouse_in_list(mouse),
        }
        false
    }

    /// Repositories view: the wheel moves the selection, a click selects
    /// the row under it; a double click is Enter
    /// (`mouse_double_click_on_row`).
    fn mouse_in_repos(&mut self, mouse: MouseEvent) {
        // -1 / 1: the wheel. 0: a left click.
        let delta: isize = match mouse.kind {
            MouseEventKind::ScrollUp => -1,
            MouseEventKind::ScrollDown => 1,
            MouseEventKind::Down(MouseButton::Left) => 0,
            _ => return,
        };
        let Some((list_rect, commits_rect, ..)) = self.repos_regions() else {
            return;
        };
        // Empty while the side panes are hidden.
        let (files_rect, patch_rect) = self.files_patch_regions().unwrap_or_default();
        let typing = self.repos_typing();
        let Some(view) = self.repos.as_mut().filter(|_| !typing) else {
            return;
        };
        if mouse_in_side_panes(&mut view.side, [commits_rect, files_rect, patch_rect], mouse, delta) {
            return;
        }
        if Self::rect_contains(list_rect, mouse.column, mouse.row) {
            if delta != 0 {
                view.select_by(delta);
                return;
            }
            view.side.side.focus = crate::app::features::refs::RefsFocus::List;
            // `undo_row_at` fits here too: the list has the same frame.
            if let Some(row) = crate::app::layout::undo_row_at(list_rect, mouse.row)
                .map(|row| view.list_state.offset() + row)
                .filter(|row| *row < view.rows.len())
            {
                view.list_state.select(Some(row));
            }
        }
    }

    /// Compare view: a click on the name of the side that is not shown, in
    /// the title of the commits, goes to it; the panes are those of the
    /// branches view.
    fn mouse_in_compare(&mut self, mouse: MouseEvent) {
        let delta: isize = match mouse.kind {
            MouseEventKind::ScrollUp => -1,
            MouseEventKind::ScrollDown => 1,
            MouseEventKind::Down(_) => 0,
            _ => return,
        };
        let (Some((commits_rect, ..)), Some((files_rect, patch_rect))) =
            (self.compare_regions(), self.files_patch_regions())
        else {
            return;
        };
        let typing = self.compare_typing();
        let Some(view) = self.compare.as_mut().filter(|_| !typing) else {
            return;
        };
        if delta == 0
            && mouse.row == commits_rect.y
            && view.other_side_at(commits_rect.width, mouse.column.saturating_sub(commits_rect.x))
        {
            view.show_other_side();
            return;
        }
        mouse_in_side_panes(&mut view.side, [commits_rect, files_rect, patch_rect], mouse, delta);
    }

    /// The right button in the Repositories view, at cell (`column`,
    /// `row`). False: the click was on none of the list, the commits and
    /// the Details pane.
    fn right_click_in_repos(&mut self, column: u16, row: u16) -> bool {
        let Some((list_rect, commits_rect, _, details_rect)) = self.repos_regions() else {
            return false;
        };
        let typing = self.repos_typing();
        let Some(view) = self.repos.as_mut().filter(|_| !typing) else {
            return true;
        };
        use crate::app::features::refs::RefsFocus;
        if Self::rect_contains(list_rect, column, row) {
            let Some(at) = crate::app::layout::undo_row_at(list_rect, row)
                .map(|at| view.list_state.offset() + at)
                .filter(|at| *at < view.rows.len())
            else {
                return true;
            };
            view.side.side.focus = RefsFocus::List;
            view.list_state.select(Some(at));
            self.open_repo_menu(column, row, true);
        } else if Self::rect_contains(commits_rect, column, row) {
            let side = &mut view.side;
            let Some(at) = crate::app::layout::refs_commit_row_at(commits_rect, row)
                .map(|at| side.preview_scroll + at)
                .filter(|at| *at < side.preview.len())
            else {
                return true;
            };
            side.side.focus = RefsFocus::Commits;
            side.side.selected = at;
            self.open_pane_commit_menu(column, row);
        } else if Self::rect_contains(details_rect, column, row) {
            self.open_repo_menu(column, row, false);
        } else {
            return false;
        }
        true
    }

    /// A right click on a row of a list selects the row first, as a left
    /// click does (`click` is the view's own handler), and what was
    /// selected with the mouse is dropped: the panes show another text.
    /// Not on the selected text itself: that click is for "Copy selection".
    fn right_click_selects(&mut self, mouse: MouseEvent, click: fn(&mut Self, MouseEvent)) {
        if self.selection_contains(mouse.column, mouse.row) {
            return;
        }
        self.clear_text_selection();
        click(self, MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), ..mouse });
    }

    /// The right button in the Options view.
    fn right_click_in_options(&mut self, mouse: MouseEvent) {
        let Some((list_rect, ..)) = self.options_regions() else {
            return;
        };
        if Self::rect_contains(list_rect, mouse.column, mouse.row) {
            self.right_click_selects(mouse, Self::mouse_in_options);
        }
        self.open_option_menu(mouse.column, mouse.row);
    }

    /// The right button on the list or the Details pane of the Stashes,
    /// Undo, Branches and tags and Reflog views: the menu of the row
    /// under the click, which is selected first, or "Copy details".
    /// False: another view, or the click is on neither pane.
    fn right_click_in_list_or_details(&mut self, mouse: MouseEvent) -> bool {
        let (column, row) = (mouse.column, mouse.row);
        // The list, the Details pane, and what a click on the list does.
        let (list, details, click): (Rect, Rect, fn(&mut Self, MouseEvent)) = match self.mode() {
            Mode::Stash => match self.stash_regions() {
                Some((list, _, details)) => (list, details, Self::mouse_in_stash),
                None => return false,
            },
            // Its commits have their menu above: only the details are left.
            Mode::Compare => match self.compare_regions() {
                Some((_, _, details)) => (Rect::default(), details, Self::mouse_in_compare),
                None => return false,
            },
            Mode::UndoList => match self.undo_regions() {
                Some((list, _, details)) => (list, details, Self::mouse_in_undo),
                None => return false,
            },
            Mode::Refs if !self.refs_filter_input() => match self.refs_regions() {
                Some((list, _, _, details)) => (list, details, Self::mouse_in_refs),
                None => return false,
            },
            // The list has its menu already (`open_reflog_menu`).
            Mode::Reflog if !self.reflog_typing() => match self.reflog_regions() {
                Some((_, _, details)) => (Rect::default(), details, Self::mouse_in_reflog),
                None => return false,
            },
            _ => return false,
        };
        if Self::rect_contains(details, column, row) {
            self.open_details_menu(column, row);
            return true;
        }
        if !Self::rect_contains(list, column, row) {
            return false;
        }
        self.right_click_selects(mouse, click);
        match self.mode() {
            Mode::Stash => self.open_stash_menu(column, row),
            Mode::UndoList => self.open_undo_menu(column, row),
            _ => self.open_ref_menu(column, row),
        }
        true
    }

    /// Options view: the wheel moves the selection, a click selects the
    /// line under it. One click never changes a value (a stray click must
    /// not change a setting); a double click is Enter
    /// (`mouse_double_click_on_row`). A click on the button asks.
    fn mouse_in_options(&mut self, mouse: MouseEvent) {
        let Some((list_rect, _, button_rect)) = self.options_regions() else {
            return;
        };
        let Some(view) = self.options.as_mut().filter(|view| !view.typing()) else {
            return;
        };
        // The button under the list: a click presses it (it asks first).
        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            view.button_focused = Self::rect_contains(button_rect, mouse.column, mouse.row);
            if view.button_focused {
                self.ask_restore_default_options();
                return;
            }
        }
        match mouse.kind {
            MouseEventKind::ScrollUp => view.select_by(-1),
            MouseEventKind::ScrollDown => view.select_by(1),
            MouseEventKind::Down(MouseButton::Left)
                if Self::rect_contains(list_rect, mouse.column, mouse.row) =>
            {
                // `undo_row_at` fits here too: the list has the same frame.
                if let Some(row) = crate::app::layout::undo_row_at(list_rect, mouse.row)
                    .map(|row| view.list_state.offset() + row)
                    .filter(|row| *row < view.rows.len())
                {
                    view.list_state.select(Some(row));
                }
            }
            _ => {}
        }
    }

    /// Undo view: the wheel moves the selection, a click selects the line
    /// under it; a double click asks to undo it, like Enter
    /// (`mouse_double_click_on_row`).
    fn mouse_in_undo(&mut self, mouse: MouseEvent) {
        let Some((list_rect, ..)) = self.undo_regions() else {
            return;
        };
        // `None` while the Changes pane is hidden.
        let side = self.files_patch_regions();
        let Some(view) = self.undo_view.as_mut() else {
            return;
        };
        // Over the Files column: a click picks a file, the wheel moves the
        // pick. Over the patch: the wheel scrolls it, a click focuses it.
        if let Some((files_rect, patch_rect)) = side {
            let delta = match mouse.kind {
                MouseEventKind::ScrollUp => -1,
                MouseEventKind::ScrollDown => 1,
                MouseEventKind::Down(MouseButton::Left) => 0,
                _ => return,
            };
            if Self::rect_contains(files_rect, mouse.column, mouse.row) {
                if delta == 0 {
                    view.focus = SideFocus::Files;
                }
                // Not while "Reading…" stands for the patch.
                if view.changes_shown() {
                    files_column_mouse(&mut view.files, &mut view.changes_scroll, files_rect, mouse.row, delta);
                }
                return;
            }
            if Self::rect_contains(patch_rect, mouse.column, mouse.row) {
                let step = crate::app::layout::pane_wheel_step(patch_rect) as isize;
                match delta {
                    0 => view.focus = SideFocus::Changes,
                    delta => view.scroll_changes(delta * step),
                }
                return;
            }
        }
        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            view.focus = SideFocus::List;
        }
        match mouse.kind {
            MouseEventKind::ScrollUp => view.select_by(-1),
            MouseEventKind::ScrollDown => view.select_by(1),
            MouseEventKind::Down(MouseButton::Left)
                if Self::rect_contains(list_rect, mouse.column, mouse.row) =>
            {
                if let Some(row) = crate::app::layout::undo_row_at(list_rect, mouse.row)
                    .map(|row| view.list_state.offset() + row)
                    .filter(|row| *row < view.rows.len())
                {
                    view.list_state.select(Some(row));
                }
            }
            _ => {}
        }
    }

    /// Refs screen: click focuses a pane / selects a ref; the wheel moves
    /// the selection in the list and scrolls the commits.
    fn mouse_in_refs(&mut self, mouse: MouseEvent) {
        // -1 / 1: the wheel. 0: a click.
        let delta: isize = match mouse.kind {
            MouseEventKind::ScrollUp => -1,
            MouseEventKind::ScrollDown => 1,
            MouseEventKind::Down(_) => 0,
            _ => return,
        };
        let Some((list_rect, commits_rect, ..)) = self.refs_regions() else {
            return;
        };
        // Empty while the side panes are hidden.
        let (files_rect, patch_rect) = self.files_patch_regions().unwrap_or_default();
        // A click on Local or Remote in the title of the list: that half
        // of Branches. The one on screen stays.
        if delta == 0 && mouse.row == list_rect.y {
            let zones = self.refs.as_ref().and_then(|refs| refs.list_title(list_rect.width).zones());
            let column = mouse.column.saturating_sub(list_rect.x);
            if let Some(at) = zones.and_then(|zones| zones.iter().position(|(a, b)| (*a..*b).contains(&column))) {
                self.switch_view_to(2 + at);
                return;
            }
        }
        let Some(refs) = self.refs.as_mut() else {
            return;
        };
        if mouse_in_side_panes(refs, [commits_rect, files_rect, patch_rect], mouse, delta) {
            return;
        }
        if Self::rect_contains(list_rect, mouse.column, mouse.row) {
            if delta != 0 {
                refs.select_by(delta);
                return;
            }
            refs.side.focus = crate::app::features::refs::RefsFocus::List;
            if let Some(row) = crate::app::layout::refs_row_at(list_rect, mouse.row) {
                let target = refs.list_state.offset() + row;
                if target < refs.rows.len() {
                    let current = refs.list_state.selected().unwrap_or(0);
                    refs.select_by(target as isize - current as isize);
                }
            }
        }
    }

    /// Stash screen: click focuses a pane / selects a stash; wheel scrolls
    /// the pane under the cursor.
    fn mouse_in_stash(&mut self, mouse: MouseEvent) {
        // -1 / 1: the wheel. 0: a click.
        let delta: isize = match mouse.kind {
            MouseEventKind::ScrollUp => -1,
            MouseEventKind::ScrollDown => 1,
            MouseEventKind::Down(_) => 0,
            _ => return,
        };
        let Some((list_rect, ..)) = self.stash_regions() else {
            return;
        };
        let Some((files_rect, diff_rect)) = self.files_patch_regions() else {
            return;
        };
        // Where the patch stood in the last frame: `wheel_target` lets a
        // burst of wheel events go one page from there at most.
        let drawn = self.drawn_scroll.stash_diff;
        let Some(stash) = self.stash.as_mut() else {
            return;
        };
        let row = stash.list_state.selected().unwrap_or(0);
        if Self::rect_contains(files_rect, mouse.column, mouse.row) {
            if delta == 0 {
                stash.focus = SideFocus::Files;
            }
            files_column_mouse(&mut stash.files, &mut stash.diff_scroll, files_rect, mouse.row, delta);
        } else if Self::rect_contains(diff_rect, mouse.column, mouse.row) {
            if delta == 0 {
                stash.focus = SideFocus::Changes;
            } else {
                stash.diff_scroll = crate::app::layout::wheel_target(
                    stash.diff_scroll,
                    drawn,
                    delta < 0,
                    diff_rect,
                );
                stash.scroll_diff(0); // stops at the end of the patch
            }
        } else if Self::rect_contains(list_rect, mouse.column, mouse.row) {
            let target = if delta == 0 {
                stash.focus = SideFocus::List;
                // Inside the border: first list row is list_rect.y + 1.
                match mouse.row.checked_sub(list_rect.y + 1) {
                    Some(r) if mouse.row + 1 < list_rect.bottom() => {
                        stash.list_state.offset() + usize::from(r)
                    }
                    _ => return,
                }
            } else {
                row.saturating_add_signed(delta)
            };
            // Selecting another stash reads its patch.
            if target != row && target < stash.entries.len() {
                stash.select(&self.repo_path, target);
            }
        }
    }

    /// Reflog view: a click focuses a pane and selects an entry or a
    /// file; the wheel moves or scrolls the pane under the cursor.
    fn mouse_in_reflog(&mut self, mouse: MouseEvent) {
        // -1 / 1: the wheel. 0: a click.
        let delta: isize = match mouse.kind {
            MouseEventKind::ScrollUp => -1,
            MouseEventKind::ScrollDown => 1,
            MouseEventKind::Down(_) => 0,
            _ => return,
        };
        let Some((list_rect, ..)) = self.reflog_regions() else {
            return;
        };
        // Hidden (`v`): no pane beside the list, and nothing is hit there.
        let (files_rect, diff_rect) = self.files_patch_regions().unwrap_or_default();
        let drawn = self.drawn_scroll.reflog_diff;
        let Some(view) = self.reflog.as_mut().filter(|view| !view.filter_input) else {
            return;
        };
        if Self::rect_contains(files_rect, mouse.column, mouse.row) {
            if delta == 0 {
                view.focus = SideFocus::Files;
            }
            files_column_mouse(&mut view.files, &mut view.diff_scroll, files_rect, mouse.row, delta);
        } else if Self::rect_contains(diff_rect, mouse.column, mouse.row) {
            if delta == 0 {
                view.focus = SideFocus::Changes;
            } else {
                view.diff_scroll = crate::app::layout::wheel_target(view.diff_scroll, drawn, delta < 0, diff_rect);
                view.scroll_diff(0); // stops at the end of the changes
            }
        } else if Self::rect_contains(list_rect, mouse.column, mouse.row) {
            if delta != 0 {
                return view.select_by(delta);
            }
            view.focus = SideFocus::List;
            if let Some(row) = crate::app::layout::undo_row_at(list_rect, mouse.row) {
                view.select_row(view.list_state.offset() + row);
            }
        }
    }

    /// Staging screen: pane focus clicks + per-pane scrolling.
    fn mouse_in_staging(&mut self, mouse: MouseEvent) {
        let up = mouse.kind == MouseEventKind::ScrollUp;
        let down = mouse.kind == MouseEventKind::ScrollDown;
        let click = matches!(mouse.kind, MouseEventKind::Down(_));
        let staging_regions = self.staging_regions();
        let drawn = self.drawn_scroll.staging_diff;
        if let Some(s) = self.staging.as_mut()
            && let Some((files_rect, diff_rect, _)) = staging_regions
        {
            if click {
                // As a key does: the refusal was about the row before.
                s.refusal = None;
                if Self::rect_contains(files_rect, mouse.column, mouse.row) {
                    s.focus = crate::app::features::staging::StagingFocus::FileList;
                    // A left click on a file selects it and shows its diff.
                    // Under the last file, or on the border: the selection
                    // stays where it is.
                    let left = matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left));
                    let row = crate::app::layout::undo_row_at(files_rect, mouse.row)
                        .map(|row| s.list_state.offset() + row)
                        .filter(|row| left && *row < s.files.len());
                    if let Some(row) = row
                        && s.list_state.selected() != Some(row)
                    {
                        s.list_state.select(Some(row));
                        s.refresh_diff(&self.repo_path);
                    }
                } else if Self::rect_contains(diff_rect, mouse.column, mouse.row) {
                    self.click_in_staging_diff(mouse.row, false);
                    return;
                }
            }
            // The wheel: scrolls the patch, moves the pick in the file list
            // (and shows that file's diff). No wrap at the ends.
            if up || down {
                if Self::rect_contains(diff_rect, mouse.column, mouse.row) {
                    s.diff_scroll =
                        crate::app::layout::wheel_target(s.diff_scroll, drawn, up, diff_rect);
                } else if Self::rect_contains(files_rect, mouse.column, mouse.row) {
                    if up {
                        let prev = match s.list_state.selected() {
                            Some(0) | None => 0,
                            Some(i) => i - 1,
                        };
                        s.list_state.select(Some(prev));
                        s.refresh_diff(&self.repo_path);
                    } else {
                        let len = s.files.len();
                        if len > 0 {
                            let next = match s.list_state.selected() {
                                Some(i) if i + 1 < len => i + 1,
                                Some(i) => i,
                                None => 0,
                            };
                            s.list_state.select(Some(next));
                            s.refresh_diff(&self.repo_path);
                        }
                    }
                }
            }
        }
    }

    /// Commit list + diff panels: focus clicks, file jumps, row select,
    /// pane-aware scrolling.
    fn mouse_in_list(&mut self, mouse: MouseEvent) {
        let up = mouse.kind == MouseEventKind::ScrollUp;
        let down = mouse.kind == MouseEventKind::ScrollDown;
        let click = matches!(mouse.kind, MouseEventKind::Down(_));
        let left_click = mouse.kind == MouseEventKind::Down(MouseButton::Left);
        if let Some((list_rect, diff_rect)) = self.commit_list_regions() {
            let diff_sections = self.commit_diff_regions();
            // Drill breadcrumb on the list's title row: hashes jump back
            // to that level, "…" pagers scroll the crumb window.
            if left_click && let Some(hit) = self.breadcrumb_click(mouse.column, mouse.row) {
                use crate::app::layout::BreadcrumbHit;
                match hit {
                    BreadcrumbHit::Root => self.drill_back_to(0),
                    BreadcrumbHit::Segment(level) => self.drill_back_to(level + 1),
                    BreadcrumbHit::PagePrev => {
                        let layout = self.breadcrumb(list_rect.width);
                        self.breadcrumb_start = Some(layout.prev_start);
                    }
                    BreadcrumbHit::PageNext => {
                        let layout = self.breadcrumb(list_rect.width);
                        self.breadcrumb_start = Some(layout.next_start);
                    }
                }
                return;
            }
            // The Files column: a click picks the file, the wheel moves
            // the pick.
            let files_rect = self.commit_files_region();
            let over_files =
                files_rect.is_some_and(|rect| Self::rect_contains(rect, mouse.column, mouse.row));
            if let Some(rect) = files_rect
                && over_files
            {
                if click {
                    self.commit_list_focus = CommitListFocus::Files;
                    // Inside the border: first file row is rect.y + 1.
                    if let Some(r) = mouse.row.checked_sub(rect.y + 1)
                        && mouse.row + 1 < rect.bottom()
                    {
                        self.select_files_row(self.diff_files_state.offset() + usize::from(r));
                    }
                } else if up || down {
                    // Like the commit list: the wheel moves the pick.
                    self.move_files_row(if up { -1 } else { 1 });
                }
                return;
            }
            // A click gives the focus to the pane under it.
            if click && self.show_commit_diff {
                if Self::rect_contains(list_rect, mouse.column, mouse.row) {
                    self.commit_list_focus = CommitListFocus::List;
                } else if diff_sections
                    .map(|(info_rect, _)| Self::rect_contains(info_rect, mouse.column, mouse.row))
                    == Some(true)
                {
                    self.commit_list_focus = CommitListFocus::DiffInfo;
                } else if Self::rect_contains(diff_rect, mouse.column, mouse.row) {
                    self.commit_list_focus = CommitListFocus::Diff;
                    self.click_in_commit_diff(mouse.row);
                }
            }
            // A click on a row of the list selects it.
            if click && let Some(visible_idx) = self.commit_list_row_at(mouse.column, mouse.row) {
                self.list_state.select(Some(visible_idx));
                self.commit_diff_scroll = 0;
                self.commit_diff_info_scroll = 0;
                self.schedule_selected_stats_load();
                return;
            }
            // The Details pane is live only for the "Uncommitted changes"
            // row: there it lists files and can be scrolled.
            if (up || down || click)
                && self.working_tree_selected()
                && let Some(details) = self.commit_details_region()
                && Self::rect_contains(details, mouse.column, mouse.row)
            {
                if click {
                    self.commit_list_focus = CommitListFocus::Details;
                } else {
                    self.working_tree.details_scroll = crate::app::layout::wheel_target(
                        self.working_tree.details_scroll,
                        self.drawn_scroll.details,
                        up,
                        details,
                    );
                    self.scroll_working_tree_details(0); // stops at the last file
                }
                return;
            }
            // The wheel scrolls the pane it is over, whatever has the
            // focus; over the list it moves the selection.
            if up || down {
                if let Some((info_rect, _)) = diff_sections
                    && Self::rect_contains(info_rect, mouse.column, mouse.row)
                {
                    let previous = self.commit_diff_info_scroll;
                    self.commit_diff_info_scroll = crate::app::layout::wheel_target(
                        self.commit_diff_info_scroll,
                        self.drawn_scroll.info,
                        up,
                        info_rect,
                    );
                    self.preserve_text_selection_on_scroll(
                        info_rect,
                        !up,
                        previous.abs_diff(self.commit_diff_info_scroll),
                    );
                    return;
                } else if self.show_commit_diff
                    && diff_sections
                        .map(|(_, patch_rect)| {
                            Self::rect_contains(patch_rect, mouse.column, mouse.row)
                        })
                        .unwrap_or(false)
                {
                    let previous = self.commit_diff_scroll;
                    if let Some((_, diff_rect)) = diff_sections {
                        self.commit_diff_scroll = crate::app::layout::wheel_target(
                            self.commit_diff_scroll,
                            self.drawn_scroll.diff,
                            up,
                            diff_rect,
                        );
                        self.preserve_text_selection_on_scroll(
                            diff_rect,
                            !up,
                            previous.abs_diff(self.commit_diff_scroll),
                        );
                    }
                    return;
                }
                if Self::rect_contains(list_rect, mouse.column, mouse.row) {
                    if up {
                        self.move_up();
                        self.commit_diff_scroll = 0;
                        self.commit_diff_info_scroll = 0;
                    } else {
                        self.move_down();
                        self.commit_diff_scroll = 0;
                        self.commit_diff_info_scroll = 0;
                    }
                    self.schedule_selected_stats_load();
                }
            }
        } else if up || down {
            // The pane positions are not known (no screen size yet): the
            // wheel still moves the selection.
            if up {
                self.move_up();
            } else {
                self.move_down();
            }
            self.schedule_selected_stats_load();
        }
    }
}

/// The wheel (`delta` -1 or 1) or a click (0) in the commits, the files
/// or the patch beside a list: the branches, the repositories and the
/// compare views. `panes`: where the three are. False: in none of them.
fn mouse_in_side_panes(
    state: &mut crate::app::features::refs::RefsState,
    panes: [Rect; 3],
    mouse: MouseEvent,
    delta: isize,
) -> bool {
    use crate::app::features::refs::RefsFocus;
    let [commits, files, patch] = panes;
    let hit = |pane| App::rect_contains(pane, mouse.column, mouse.row);
    if hit(files) {
        if delta == 0 {
            state.side.focus = RefsFocus::Files;
        }
        // Not while "Reading…" stands for the patch.
        if state.changes_shown() {
            files_column_mouse(&mut state.side.files, &mut state.side.changes_scroll, files, mouse.row, delta);
        }
    } else if hit(patch) {
        if delta == 0 {
            state.side.focus = RefsFocus::Changes;
        }
        let step = crate::app::layout::pane_wheel_step(patch) as isize;
        state.scroll_changes(delta * step);
    } else if hit(commits) {
        if delta != 0 {
            state.select_commit_by(delta);
            return true;
        }
        state.side.focus = RefsFocus::Commits;
        if let Some(row) = crate::app::layout::refs_commit_row_at(commits, mouse.row)
            && state.preview_scroll + row < state.preview.len()
        {
            state.side.selected = state.preview_scroll + row;
        }
    } else {
        return false;
    }
    true
}

/// A click (`delta` 0) or a wheel step (-1 / 1) over a Files column drawn
/// in `rect`: the click picks the row under it, the wheel moves the pick,
/// as in the commit list. `scroll` is the first line of the patch shown.
fn files_column_mouse(
    files: &mut DiffFiles,
    scroll: &mut usize,
    rect: Rect,
    mouse_row: u16,
    delta: isize,
) {
    if delta != 0 {
        files.move_row(delta, scroll);
    // Inside the border: the first file row is rect.y + 1.
    } else if let Some(row) = mouse_row.checked_sub(rect.y + 1)
        && mouse_row + 1 < rect.bottom()
    {
        files.select_row(files.list_state.offset() + usize::from(row), scroll);
    }
}

#[cfg(test)]
mod tests {
    use crate::app::App;
    use crate::app::features::commit_list::testing::{
        app_with, commit, draw, linear, merge_chain, press, press_all, rows_of, screen,
        set_screen,
    };
    use crate::app::models::{
        CommitListFocus, ConfirmAction, ContextMenuAction, Mode, ResizeTarget, parse_diff_files,
    };
    use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    use ratatui::layout::Rect;

    /// Sends one mouse event without modifiers; `true` when it quits.
    fn mouse(app: &mut App, kind: MouseEventKind, column: u16, row: u16) -> bool {
        app.handle_mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        })
    }

    // ── The other views: a click selects the row under it ────────────────

    /// An app on a repository with a remote, the screen 140 x 30.
    fn other_view_app(name: &str) -> (App, std::path::PathBuf) {
        let dir = crate::git::refs::testing::repo(name);
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 140, 30))));
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        (app, dir)
    }

    fn end_other_view(dir: &std::path::Path) {
        crate::app::layout::TEST_SCREEN.with(|area| area.set(None));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Compare view: the name of the other side is a button, a double
    /// click on a commit is Enter, a right click its menu, and the border
    /// between the panes is dragged.
    #[test]
    fn compare_is_worked_with_the_mouse() {
        use crate::app::features::refs::RefsFocus;
        let (mut app, dir) = other_view_app("mouse-compare");
        app.switch_view_to(2);
        app.refs.as_mut().unwrap().select_named(Some("refs/heads/topic"));
        app.run_compare_action(ContextMenuAction::CompareWithCurrent);
        let wait = |app: &mut App, done: fn(&crate::app::features::compare::CompareView) -> bool| {
            for _ in 0..2000 {
                app.maybe_poll_compare();
                if done(app.compare.as_ref().unwrap()) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            panic!("not read");
        };
        wait(&mut app, |view| !view.facts_reading() && view.side.preview.len() == 2 && view.side.changes_shown());
        let (commits, changes, details) = app.compare_regions().unwrap();
        // Title: ` [topic 2]  main 1 `.
        click(&mut app, commits.x + 3, commits.y);
        assert!(app.compare.as_ref().unwrap().shows_to(), "the side shown stays");
        click(&mut app, commits.x + 14, commits.y);
        assert!(!app.compare.as_ref().unwrap().shows_to());
        click(&mut app, commits.x + 3, commits.y);
        wait(&mut app, |view| view.side.preview.len() == 2);

        click(&mut app, commits.x + 5, commits.y + 2);
        assert_eq!(app.compare.as_ref().unwrap().side.side.selected, 1);
        click(&mut app, commits.x + 5, commits.y + 2);
        assert!(app.compare.as_ref().unwrap().only_commit(), "double click: this commit only");

        mouse(&mut app, MouseEventKind::Down(MouseButton::Right), commits.x + 5, commits.y + 1);
        assert_eq!(app.compare.as_ref().unwrap().side.side.selected, 0);
        assert!(app.context_menu.take().unwrap().actions.contains(&ContextMenuAction::CompareAsTheyAre));
        mouse(&mut app, MouseEventKind::Down(MouseButton::Right), details.x + 3, details.y + 1);
        assert_eq!(app.context_menu.take().unwrap().actions, [ContextMenuAction::CopyDetails]);

        click(&mut app, changes.right() - 3, changes.y + 2);
        assert_eq!(app.compare.as_ref().unwrap().side.side.focus, RefsFocus::Changes);
        let before = app.splits.compare.list_pct;
        click(&mut app, changes.x, changes.y + 4);
        drag(&mut app, changes.x + 14, changes.y + 4);
        assert!(app.splits.compare.list_pct > before, "{} from {before}", app.splits.compare.list_pct);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Stashes: a click on a stash selects it and shows its changes; a
    /// click on the changes or on the Files column gives it the focus; a
    /// click on a file there shows only that file; a click on the border
    /// or under the last stash changes nothing.
    #[test]
    fn a_click_selects_a_stash() {
        use crate::git::refs::testing::run;
        let (mut app, dir) = other_view_app("mouse-stash");
        for n in 1..=3 {
            std::fs::write(dir.join("a.txt"), format!("stash {n}\n")).unwrap();
            run(&dir, &["stash", "push", "-q", "-m", &format!("idea {n}")]);
        }
        app.enter_stash();
        let (list, ..) = app.stash_regions().unwrap();
        let (files, diff) = app.files_patch_regions().unwrap();
        let message = |app: &App| app.stash.as_ref().unwrap().selected().unwrap().message.clone();
        assert!(message(&app).contains("idea 3"), "newest first");
        click(&mut app, list.x + 4, list.y + 1 + 2);
        assert!(message(&app).contains("idea 1"), "{}", message(&app));
        assert!(app.stash.as_ref().unwrap().diff_lines.iter().any(|line| line.contains("stash 1")));
        assert_eq!(app.stash.as_ref().unwrap().focus, crate::app::features::diff_files::SideFocus::List);
        // The border and the empty rows under the list.
        click(&mut app, list.x + 4, list.y);
        click(&mut app, list.x + 4, list.y + 1 + 9);
        assert!(message(&app).contains("idea 1"));
        click(&mut app, diff.x + 4, diff.y + 2);
        assert_eq!(app.stash.as_ref().unwrap().focus, crate::app::features::diff_files::SideFocus::Changes);
        assert!(message(&app).contains("idea 1"), "the selection stays");
        // The Files column: these stashes have one file, so a click on it
        // gives the focus and picks nothing.
        click(&mut app, files.x + 4, files.y + 1);
        let stash = app.stash.as_ref().unwrap();
        assert_eq!((stash.focus, stash.files.only()), (crate::app::features::diff_files::SideFocus::Files, None));
        // Two files: a click picks one, a click on "All files" lets go.
        let lines: Vec<String> = [
            "diff --git a/a.txt b/a.txt",
            "+one",
            "diff --git a/b.txt b/b.txt",
            "+two",
            "+three",
        ]
        .map(String::from)
        .to_vec();
        let stash = app.stash.as_mut().unwrap();
        stash.files.set(&lines);
        stash.diff_lines = lines;
        click(&mut app, files.x + 4, files.y + 1 + 2);
        let stash = app.stash.as_ref().unwrap();
        assert_eq!(stash.files.only(), Some(1), "the second file");
        assert_eq!(stash.shown_lines(), ["diff --git a/b.txt b/b.txt", "+two", "+three"]);
        wheel_up(&mut app, files.x + 4, files.y + 1);
        assert_eq!(app.stash.as_ref().unwrap().files.only(), Some(0), "the wheel moves the pick");
        click(&mut app, files.x + 4, files.y + 1);
        assert_eq!(app.stash.as_ref().unwrap().files.only(), None, "All files");
        click(&mut app, files.x + 4, files.bottom() - 1);
        assert_eq!(app.stash.as_ref().unwrap().files.only(), None, "the border picks nothing");
        // The border between the column and the patch is dragged like the
        // one in the commit list, and it is the same width.
        assert_eq!(
            app.resize_target_at(files.right(), files.y + 2),
            Some(ResizeTarget::FilesPatch)
        );
        app.apply_resize(ResizeTarget::FilesPatch, diff.x + diff.width / 2, files.y + 2);
        assert!(app.splits.files_pct > 30, "{}", app.splits.files_pct);
        assert!(app.files_patch_regions().unwrap().0.width > files.width);
        app.splits.files_pct = 30;
        // A double click on a stash asks to pop it, as `p` does.
        click(&mut app, list.x + 4, list.y + 1 + 1);
        assert!(matches!(app.mode(), Mode::Stash), "one click only selects");
        click(&mut app, list.x + 4, list.y + 1 + 1);
        assert!(
            matches!(app.mode(), Mode::Confirm(ConfirmAction::StashPop { .. }, _)),
            "{:?}",
            app.mode()
        );
        end_other_view(&dir);
    }

    /// Branches: a click on Local or Remote in the title of the list
    /// shows that half; on the one shown, or beside the names, nothing.
    #[test]
    fn a_click_on_a_name_in_the_title_shows_that_half_of_branches() {
        use crate::git::RefGroup;
        let (mut app, dir) = other_view_app("mouse-refs-title");
        app.enter_refs(RefGroup::Local);
        let (list, ..) = app.refs_regions().unwrap();
        let group = |app: &App| app.refs.as_ref().unwrap().group;
        let zones = |app: &App| app.refs.as_ref().unwrap().list_title(list.width).zones().unwrap();

        let [_, remote] = zones(&app);
        click(&mut app, list.x + remote.0, list.y);
        assert_eq!(group(&app), RefGroup::Remote);
        // The names moved: the brackets are on the other one now.
        let [local, remote] = zones(&app);
        click(&mut app, list.x + remote.1 - 1, list.y);
        assert_eq!(group(&app), RefGroup::Remote, "the one shown stays");
        click(&mut app, list.x + local.1, list.y);
        assert_eq!(group(&app), RefGroup::Remote, "the gap between the names");
        click(&mut app, list.x + local.0, list.y + 1);
        assert_eq!(group(&app), RefGroup::Remote, "one row lower is not the title");
        click(&mut app, list.x + local.0, list.y);
        assert_eq!(group(&app), RefGroup::Local);
        end_other_view(&dir);
    }

    /// Branches: a click on a row of the list selects that ref (the rows
    /// start under the column header); a click on the commits pane gives
    /// it the focus; the header and the border select nothing.
    #[test]
    fn a_click_selects_a_branch() {
        use crate::app::features::refs::RefsFocus;
        let (mut app, dir) = other_view_app("mouse-refs");
        app.enter_refs(crate::git::RefGroup::Local);
        let (list, commits, _, _) = app.refs_regions().unwrap();
        let names: Vec<String> = {
            let refs = app.refs.as_ref().unwrap();
            refs.rows.iter().map(|index| refs.entries[*index].name.clone()).collect()
        };
        assert!(names.len() >= 3, "{names:?}");
        let selected = |app: &App| app.refs.as_ref().unwrap().selected().unwrap().name.clone();
        // Border, then the header: the first ref is on the third row.
        for (row, name) in names.iter().enumerate().rev() {
            click(&mut app, list.x + 6, list.y + 2 + row as u16);
            assert_eq!(&selected(&app), name, "row {row}");
        }
        let before = selected(&app);
        click(&mut app, list.x + 6, list.y);
        click(&mut app, list.x + 6, list.y + 1);
        click(&mut app, list.x + 6, list.y + 2 + names.len() as u16 + 3);
        assert_eq!(selected(&app), before, "border, header and empty rows select nothing");
        assert_eq!(app.refs.as_ref().unwrap().side.focus, RefsFocus::List);
        assert!(commits.width > 0, "140 columns: the commits pane is there");
        click(&mut app, commits.x + 4, commits.y + 1);
        assert_eq!(app.refs.as_ref().unwrap().side.focus, RefsFocus::Commits);
        assert_eq!(selected(&app), before);
        // A double click on a branch is Enter: it switches to it.
        let other = names
            .iter()
            .position(|name| Some(name) != crate::git::current_branch(&dir).as_ref())
            .unwrap();
        for _ in 0..2 {
            click(&mut app, list.x + 6, list.y + 2 + other as u16);
        }
        assert_eq!(crate::git::current_branch(&dir).as_ref(), Some(&names[other]));
        end_other_view(&dir);
    }

    /// The Files column of the undo list and of branches / tags: a click
    /// on a file shows only its changes, the wheel moves the pick, the
    /// border beside the patch can be dragged. While the changes of
    /// another row are read, a click picks nothing.
    #[test]
    fn a_click_picks_a_file_in_the_undo_list_and_in_branches() {
        use crate::app::features::diff_files::SideFocus;
        use crate::app::features::refs::RefsFocus;
        use crate::app::features::undo::UndoAction;
        let (mut app, dir) = other_view_app("mouse-files");
        let lines: Vec<String> = [
            "commit 1234567",
            "diff --git a/a.txt b/a.txt",
            "+one",
            "diff --git a/b.txt b/b.txt",
            "+two",
        ]
        .map(String::from)
        .to_vec();

        // The undo list.
        app.undo.record(
            &dir,
            UndoAction::BranchRenamed {
                old: "x".into(),
                new: "y".into(),
            },
        );
        press(&mut app, KeyCode::Char('u'));
        let (files, patch) = app.files_patch_regions().unwrap();
        let view = app.undo_view.as_mut().unwrap();
        view.files.set(&lines);
        view.changes = lines.clone();
        view.changes_for = view.selected().map(|row| row.entry.id.clone());
        // Nothing is read over what the test put there.
        view.changes_rx = None;
        click(&mut app, files.x + 3, files.y + 1 + 1);
        let view = app.undo_view.as_ref().unwrap();
        assert_eq!((view.focus, view.files.only()), (SideFocus::Files, Some(0)));
        assert_eq!(view.files.shown(&view.changes), &lines[1..3]);
        wheel_down(&mut app, files.x + 3, files.y + 1);
        assert_eq!(app.undo_view.as_ref().unwrap().files.only(), Some(1));
        click(&mut app, patch.x + 3, patch.y + 1);
        assert_eq!(app.undo_view.as_ref().unwrap().focus, SideFocus::Changes);
        assert_eq!(app.resize_target_at(files.right(), files.y + 1), Some(ResizeTarget::FilesPatch));
        // "Reading…" is on screen: its files are not there to be picked.
        let view = app.undo_view.as_mut().unwrap();
        view.changes_for = None;
        let mut scroll = 0;
        view.files.select_row(0, &mut scroll);
        click(&mut app, files.x + 3, files.y + 1 + 2);
        assert_eq!(app.undo_view.as_ref().unwrap().files.only(), None);
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Esc);

        // Branches: the same under the commits of the selected ref.
        app.enter_refs(crate::git::RefGroup::Local);
        let (files, patch) = app.files_patch_regions().unwrap();
        let (.., changes, _) = app.refs_regions().unwrap();
        assert_eq!((files.x, files.y, patch.right()), (changes.x, changes.y, changes.right()));
        let refs = app.refs.as_mut().unwrap();
        refs.preview = vec![crate::git::RefLogLine {
            hash: "1234567".into(),
            short_hash: "1234567".into(),
            date: String::new(),
            author: String::new(),
            subject: String::new(),
            only_here: false,
        }];
        refs.side.files.set(&lines);
        refs.side.changes = lines.clone();
        refs.side.changes_for = Some("1234567".into());
        click(&mut app, files.x + 3, files.y + 1 + 2);
        let refs = app.refs.as_ref().unwrap();
        assert_eq!((refs.side.focus, refs.side.files.only()), (RefsFocus::Files, Some(1)));
        wheel_up(&mut app, files.x + 3, files.y + 1);
        assert_eq!(app.refs.as_ref().unwrap().side.files.only(), Some(0));
        click(&mut app, files.x + 3, files.y + 1);
        assert_eq!(app.refs.as_ref().unwrap().side.files.only(), None, "All files");
        click(&mut app, patch.x + 3, patch.y + 1);
        assert_eq!(app.refs.as_ref().unwrap().side.focus, RefsFocus::Changes);
        assert_eq!(app.resize_target_at(files.right(), files.y + 1), Some(ResizeTarget::FilesPatch));
        end_other_view(&dir);
    }

    /// Options: a click on a line selects it and changes no value, a
    /// double click is Enter; a
    /// click on the button under the list presses it (it asks, or says
    /// that there is nothing to restore); the wheel moves the selection.
    #[test]
    fn a_click_selects_an_option_and_a_double_click_changes_it() {
        let (mut app, dir) = other_view_app("mouse-options");
        press(&mut app, KeyCode::Char('o'));
        let (list, _, button) = app.options_regions().unwrap();
        let before = app.current_settings();
        let selected = |app: &App| app.options.as_ref().unwrap().list_state.selected();
        click(&mut app, list.x + 6, list.y + 1 + 4);
        assert_eq!(selected(&app), Some(4));
        click(&mut app, list.x + 6, list.y + 1 + 2);
        assert_eq!(selected(&app), Some(2));
        assert_eq!(app.current_settings(), before, "a click changes no value");
        mouse(&mut app, MouseEventKind::ScrollDown, list.x + 6, list.y + 3);
        assert_eq!(selected(&app), Some(3));
        mouse(&mut app, MouseEventKind::ScrollUp, list.x + 6, list.y + 3);
        assert_eq!(selected(&app), Some(2));
        // The button: everything is at its default, so it says so.
        click(&mut app, button.x + 6, button.y + 2);
        assert!(app.options.as_ref().unwrap().button_focused);
        assert!(matches!(app.mode(), Mode::Options));
        assert!(app.status_message.as_deref().is_some_and(|said| said.contains("already")), "{:?}", app.status_message);
        // A double click is Enter: the value changes, once.
        click(&mut app, list.x + 6, list.y + 1 + 2);
        assert_eq!(app.current_settings(), before, "a click changes no value");
        click(&mut app, list.x + 6, list.y + 1 + 2);
        let changed = app.current_settings();
        assert_ne!(changed, before, "a double click is Enter");
        click(&mut app, list.x + 6, list.y + 1 + 2);
        assert_eq!(app.current_settings(), changed, "a third click starts over");
        // With something to restore, the click on the button asks — No
        // preselected.
        click(&mut app, button.x + 6, button.y + 2);
        assert!(matches!(app.mode(), Mode::Confirm(ConfirmAction::RestoreOptions { .. }, false)));
        end_other_view(&dir);
    }

    /// Options: the right button opens the menu of the view ("Copy
    /// description"), on a line of the list after selecting it; never the
    /// copy entries of the commit selected in the commit list. Text is
    /// selected by dragging, and the menu then has "Copy selection" first.
    #[test]
    fn options_have_their_own_menu_and_text_selection() {
        use ContextMenuAction::{CopySelection, OptionCopyDescription};
        let mut app = list(5, "mouse-options-menu");
        assert!(app.selected_commit().is_some());
        press(&mut app, KeyCode::Char('o'));
        let (list, about, button) = app.options_regions().unwrap();
        let selected = |app: &App| app.options.as_ref().unwrap().list_state.selected();
        // Every pane, also where the commit list has its Details pane.
        let details = app.commit_details_region().unwrap();
        for (column, row) in [
            (about.x + 3, about.y + 2),
            (button.x + 3, button.y + 2),
            (details.x + 3, details.y + 1),
            (list.x + 3, list.y + 1),
        ] {
            right_click(&mut app, column, row);
            let menu = app.context_menu.take().expect("a menu");
            assert_eq!(menu.actions, [OptionCopyDescription], "at {column}, {row}");
        }
        assert_eq!(selected(&app), Some(0), "the line under the click is selected");
        // The text copied is the pane's, a paragraph a line.
        let text = crate::ui::screens::options::about_text(&app).unwrap();
        assert!(text.starts_with("Session\n") && text.contains("Enter or Space folds"), "{text}");
        // `.` opens the same menu, `y` copies without it.
        press(&mut app, KeyCode::Char('.'));
        assert_eq!(app.context_menu.take().unwrap().actions, [OptionCopyDescription]);
        press(&mut app, KeyCode::Char('y'));
        assert!(app.status_message.as_deref().is_some_and(|said| said.contains("lipboard") || said.contains("Copied")));
        // A drag in the About pane selects; one click is no double click.
        click(&mut app, about.x + 3, about.y + 1);
        assert!(app.text_selection.is_none(), "a click selects nothing");
        mouse(&mut app, MouseEventKind::Drag(MouseButton::Left), about.x + 9, about.y + 1);
        mouse(&mut app, MouseEventKind::Up(MouseButton::Left), about.x + 9, about.y + 1);
        let selection = app.text_selection.as_mut().expect("a selection");
        assert_eq!(
            (selection.panel_start_column, selection.panel_end_column),
            (about.x + 1, about.right() - 2),
            "kept inside the About pane"
        );
        // The renderer reads the text from the screen.
        selection.text = "Session".into();
        right_click(&mut app, about.x + 4, about.y + 1);
        assert_eq!(app.context_menu.take().unwrap().actions, [CopySelection, OptionCopyDescription]);
        // Another line: the pane shows another text, the selection goes.
        right_click(&mut app, list.x + 3, list.y + 1 + 2);
        assert_eq!(selected(&app), Some(2));
        assert!(app.text_selection.is_none());
        app.context_menu = None;
        app.text_selection = Some(Default::default());
        press(&mut app, KeyCode::Char('j'));
        assert!(app.text_selection.is_none(), "a key drops the selection");
        // Leaving the view drops a selection too (the first Esc drops it
        // itself, so it is set again).
        app.text_selection = Some(Default::default());
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Normal) && app.text_selection.is_none());
        crate::app::layout::TEST_SCREEN.with(|area| area.set(None));
    }

    /// The labels of the menu that is open, which is closed.
    fn menu_labels(app: &mut App) -> Vec<&'static str> {
        let menu = app.context_menu.take().expect("a menu");
        menu.actions.iter().map(|action| action.label(true)).collect()
    }

    /// Run the entry of the open menu whose label starts with `label`.
    fn run_entry(app: &mut App, label: &str) {
        let menu = app.context_menu.as_mut().expect("a menu");
        menu.selected = (menu.actions.iter())
            .position(|action| action.label(true).starts_with(label))
            .unwrap_or_else(|| panic!("no entry {label}"));
        app.execute_context_menu_action();
    }

    /// Stashes: the right button on a stash selects it and opens the menu
    /// of the list, whose entries are its keys (drop asks, No preselected);
    /// on the Details pane it offers to copy the details. `.` is the same
    /// menu, `y` copies the name.
    #[test]
    fn stashes_have_a_menu_of_the_list_and_of_the_details() {
        use crate::git::refs::testing::run;
        let (mut app, dir) = other_view_app("mouse-stash-menu");
        // Without a stash: a new one only.
        app.enter_stash();
        let (list, _, details) = app.stash_regions().unwrap();
        right_click(&mut app, list.x + 4, list.y + 1);
        assert_eq!(menu_labels(&mut app), ["Stash the uncommitted changes\u{2026}  W"]);
        right_click(&mut app, details.x + 4, details.y + 1);
        assert!(app.context_menu.is_none(), "nothing to copy");
        press(&mut app, KeyCode::Esc);
        for n in 1..=3 {
            std::fs::write(dir.join("a.txt"), format!("stash {n}\n")).unwrap();
            run(&dir, &["stash", "push", "-q", "-m", &format!("idea {n}")]);
        }
        app.enter_stash();
        let message = |app: &App| app.stash.as_ref().unwrap().selected().unwrap().message.clone();
        right_click(&mut app, list.x + 4, list.y + 1 + 2);
        assert!(message(&app).contains("idea 1"), "the stash under the click");
        let menu = app.context_menu.as_ref().unwrap();
        assert!(menu.actions.last().unwrap().is_destructive(), "drop is fenced off");
        assert!(menu.actions.iter().all(|action| !matches!(action, ContextMenuAction::CopyHash)));
        run_entry(&mut app, "Drop this stash");
        assert!(matches!(app.mode(), Mode::Confirm(ConfirmAction::StashDrop { .. }, false)), "it asks, No first");
        press(&mut app, KeyCode::Esc);
        assert!(message(&app).contains("idea 1"), "nothing dropped");
        // The Details pane: its text, whole.
        right_click(&mut app, details.x + 4, details.y + 1);
        assert_eq!(app.context_menu.take().unwrap().actions, [ContextMenuAction::CopyDetails]);
        let text = crate::ui::screens::details_text(&app).unwrap();
        assert!(text.starts_with("stash@{2}") && text.contains("Message: ") && text.contains("idea 1"), "{text}");
        // `.` from the list: the same menu.
        press(&mut app, KeyCode::Char('.'));
        let labels = menu_labels(&mut app);
        assert_eq!(labels.len(), 7);
        assert_eq!(labels[2], "Copy all diff changes", "the stash has a diff");
        // The patch pane: the whole diff (one file: no "of this file").
        let (_, patch) = app.files_patch_regions().unwrap();
        right_click(&mut app, patch.x + 3, patch.y + 2);
        let entries = app.context_menu.take().unwrap().actions;
        assert!(entries.contains(&ContextMenuAction::CopyDiff) && !entries.contains(&ContextMenuAction::CopyFileDiff));
        end_other_view(&dir);
    }

    /// Undo: the right button on an entry selects it and opens the menu
    /// of the list (undo asks); on the Details pane "Copy details". A
    /// double click on the selected entry asks to undo it, one click not.
    #[test]
    fn the_undo_list_has_a_menu_and_its_double_click() {
        use crate::app::features::undo::UndoAction;
        let (mut app, dir) = other_view_app("mouse-undo-menu");
        for (old, new) in [("a", "b"), ("c", "d")] {
            app.undo.record(&dir, UndoAction::BranchRenamed { old: old.into(), new: new.into() });
        }
        press(&mut app, KeyCode::Char('u'));
        let (list, _, details) = app.undo_regions().unwrap();
        let selected = |app: &App| app.undo_view.as_ref().unwrap().list_state.selected();
        right_click(&mut app, list.x + 4, list.y + 1 + 1);
        assert_eq!(selected(&app), Some(1));
        let labels = menu_labels(&mut app);
        assert!(labels[0].starts_with("Copy the line") && labels.contains(&"Copy details"), "{labels:?}");
        assert!(labels.last().unwrap().starts_with("Forget all"));
        right_click(&mut app, details.x + 4, details.y + 1);
        assert_eq!(app.context_menu.take().unwrap().actions, [ContextMenuAction::CopyDetails]);
        assert!(crate::ui::screens::details_text(&app).unwrap().contains("Undo will:"));
        // One click on the selected entry asks nothing; the second is
        // Enter: it asks, or says why the entry cannot be undone.
        app.status_message = None;
        click(&mut app, list.x + 4, list.y + 1 + 1);
        assert!(matches!(app.mode(), Mode::UndoList) && app.status_message.is_none());
        click(&mut app, list.x + 4, list.y + 1 + 1);
        assert!(!matches!(app.mode(), Mode::UndoList) || app.status_message.is_some(), "a double click is Enter");
        end_other_view(&dir);
    }

    /// Branches and tags: the right button on a ref selects it and opens
    /// the menu of the ref, without what its kind has no use for; on the
    /// Details pane "Copy details". `.` opens the menu of the pane that
    /// has the keys. Reflog: its Details pane has "Copy details" too.
    #[test]
    fn refs_and_reflog_have_menus_of_their_own() {
        use crate::app::features::refs::RefsFocus;
        let (mut app, dir) = other_view_app("mouse-refs-menu");
        press(&mut app, KeyCode::Char('b'));
        let (list, commits, _, details) = app.refs_regions().unwrap();
        // The rows start under the header of the list.
        let top = 2;
        right_click(&mut app, list.x + 4, list.y + top);
        let entry = app.refs.as_ref().unwrap().selected().unwrap().clone();
        let labels = menu_labels(&mut app);
        assert_eq!(labels[..2], ["Copy name  y", "Copy details"]);
        assert_eq!(labels.iter().any(|label| label.starts_with("Switch")), !entry.is_head, "{labels:?}");
        assert!(labels.iter().any(|label| label.starts_with("Set or drop the upstream")), "a local branch");
        assert!(labels.last().unwrap().starts_with("Delete on the remote"));
        right_click(&mut app, details.x + 4, details.y + 1);
        assert_eq!(app.context_menu.take().unwrap().actions, [ContextMenuAction::CopyDetails]);
        assert!(crate::ui::screens::details_text(&app).unwrap().starts_with(&entry.full_name));
        // `.`: the ref from the list, the commit from the commits pane.
        press(&mut app, KeyCode::Char('.'));
        assert_eq!(menu_labels(&mut app)[0], "Copy name  y");
        if commits.width > 0 && !app.refs.as_ref().unwrap().preview.is_empty() {
            app.refs.as_mut().unwrap().side.focus = RefsFocus::Commits;
            press(&mut app, KeyCode::Char('.'));
            assert_eq!(menu_labels(&mut app)[0], "Copy full hash");
        }
        // Remote branches: no rename, no upstream, no push.
        app.switch_view_to(3);
        if app.refs.as_ref().unwrap().selected().is_some() {
            press(&mut app, KeyCode::Char('.'));
            let labels = menu_labels(&mut app);
            assert!(!labels.iter().any(|label| label.starts_with("Rename") || label.starts_with("Push")), "{labels:?}");
        }
        // A question over the view: the right button opens nothing behind it.
        press(&mut app, KeyCode::Char('2'));
        press(&mut app, KeyCode::Char('B'));
        assert!(matches!(app.mode(), Mode::RefChoice));
        for (column, row) in [(list.x + 4, list.y + top), (details.x + 4, details.y + 1)] {
            right_click(&mut app, column, row);
            let entries = app.context_menu.take().map(|menu| menu.actions).unwrap_or_default();
            assert!(entries.iter().all(|entry| *entry == ContextMenuAction::PasteClipboard), "{entries:?}");
        }
        press(&mut app, KeyCode::Esc);
        // The reflog.
        press(&mut app, KeyCode::Char('6'));
        assert!(matches!(app.mode(), Mode::Reflog));
        let (_, _, details) = app.reflog_regions().unwrap();
        right_click(&mut app, details.x + 4, details.y + 1);
        let entries = app.context_menu.take().map(|menu| menu.actions).unwrap_or_default();
        match app.reflog.as_ref().unwrap().selected() {
            Some(_) => assert_eq!(entries, [ContextMenuAction::CopyDetails]),
            None => assert!(entries.is_empty()),
        }
        end_other_view(&dir);
    }

    /// The menu of a ref pins and unpins it, from a right click on the
    /// list too while another pane has the keys; not on the main branch.
    #[test]
    fn the_menu_of_a_ref_pins_and_unpins_it() {
        use crate::app::features::refs::RefsFocus;
        let (mut app, dir) = other_view_app("mouse-pin-menu");
        press(&mut app, KeyCode::Char('b'));
        let (list, ..) = app.refs_regions().unwrap();
        let name = |app: &App| app.refs.as_ref().unwrap().selected().unwrap().name.clone();
        // The rows start under the header of the list: main, then two.
        let last = list.y + 4;
        right_click(&mut app, list.x + 4, last - 2);
        assert_eq!(name(&app), "main");
        let labels = menu_labels(&mut app);
        assert!(!labels.iter().any(|label| label.contains("in to the top") || label.starts_with("Unpin")), "{labels:?}");

        app.refs.as_mut().unwrap().side.focus = RefsFocus::Commits;
        right_click(&mut app, list.x + 4, last);
        let pinned = name(&app);
        run_entry(&mut app, "Pin to the top");
        assert_eq!((name(&app), app.refs.as_ref().unwrap().list_state.selected()), (pinned.clone(), Some(1)));
        right_click(&mut app, list.x + 4, last - 1);
        run_entry(&mut app, "Unpin");
        assert_eq!(app.status_message, Some(format!("Unpinned {pinned}.")));
        end_other_view(&dir);
    }

    /// The debugger has a menu of its keys. In every view but the commit list and staging a key drops what is
    /// selected with the mouse, and so does the wheel.
    #[test]
    fn debugger_menu_details_menu_and_selections_of_cells() {
        let mut app = list(5, "mouse-debugger-menu");
        // A key keeps a selection in the commit list.
        app.text_selection = Some(Default::default());
        press(&mut app, KeyCode::Char('j'));
        assert!(app.text_selection.is_some());
        app.text_selection = None;
        app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);
        assert!(matches!(app.mode(), Mode::Debugger));
        right_click(&mut app, 20, 10);
        assert_eq!(menu_labels(&mut app), ["Find in the log…  /", "Copy the events  y", "Save the events as…  w", "Clear the events  c"]);
        press(&mut app, KeyCode::Char('.'));
        run_entry(&mut app, "Clear the events");
        assert!(crate::ui::screens::debugger::log_text(&app).lines().count() <= 2, "cleared");
        app.text_selection = Some(Default::default());
        wheel_down(&mut app, 20, 10);
        assert!(app.text_selection.is_none(), "the wheel drops it");
        app.text_selection = Some(Default::default());
        press(&mut app, KeyCode::Char('j'));
        assert!(app.text_selection.is_none(), "a key drops it");
        crate::app::layout::TEST_SCREEN.with(|area| area.set(None));
    }

    /// The copy entries of a commit are a menu of the commit list: in
    /// another view the same cells belong to other panes.
    #[test]
    fn commit_copy_menu_only_in_the_commit_list() {
        let mut app = list(5, "mouse-commit-menu-views");
        let details = app.commit_details_region().unwrap();
        assert!(app.is_commit_context_position(details.x + 3, details.y + 1));
        for key in ['u', 'o'] {
            press(&mut app, KeyCode::Char(key));
            assert!(!matches!(app.mode(), Mode::Normal), "{key}");
            assert!(!app.is_commit_context_position(details.x + 3, details.y + 1), "{key}");
            press(&mut app, KeyCode::Esc);
        }
        crate::app::layout::TEST_SCREEN.with(|area| area.set(None));
    }

    /// A left button press.
    fn click(app: &mut App, column: u16, row: u16) -> bool {
        mouse(app, MouseEventKind::Down(MouseButton::Left), column, row)
    }

    /// A right button press.
    fn right_click(app: &mut App, column: u16, row: u16) -> bool {
        mouse(app, MouseEventKind::Down(MouseButton::Right), column, row)
    }

    /// One wheel notch down at that cell.
    fn wheel_down(app: &mut App, column: u16, row: u16) {
        mouse(app, MouseEventKind::ScrollDown, column, row);
    }

    /// One wheel notch up at that cell.
    fn wheel_up(app: &mut App, column: u16, row: u16) {
        mouse(app, MouseEventKind::ScrollUp, column, row);
    }

    /// `len` commits on a 100x30 terminal, the first selected. The list
    /// takes rows 1..21 (commits from row 2), the details 21..29.
    fn list(len: usize, name: &str) -> App {
        let mut app = app_with(linear(len), name);
        set_screen(100, 30);
        app.list_state.select(Some(0));
        app
    }

    /// The same with the diff pane shown: list 40 columns, to its right
    /// the info pane over the Files column and the patch.
    fn list_with_diff(len: usize, name: &str) -> App {
        let mut app = list(len, name);
        app.show_commit_diff = true;
        app
    }

    /// Gives the selected commit a diff of three files of five lines each.
    fn give_diff(app: &mut App) {
        let hash = app.selected_commit().unwrap().hash.clone();
        let lines: Vec<String> = ["one.rs", "two.rs", "three.rs"]
            .iter()
            .flat_map(|file| {
                [
                    format!("diff --git a/{file} b/{file}"),
                    format!("--- a/{file}"),
                    format!("+++ b/{file}"),
                    "@@ -1 +1 @@".to_string(),
                    format!("+line of {file}"),
                ]
            })
            .collect();
        app.commit_diff_file_cache
            .insert(hash.clone(), parse_diff_files(&lines));
        app.commit_diff_cache.insert(hash, lines);
    }

    /// A point inside `rect`, off its border.
    fn inside(rect: Rect) -> (u16, u16) {
        (rect.x + 2, rect.y + 2)
    }

    // ── The list ─────────────────────────────────────────────────────────

    /// A click anywhere on a commit row selects it, resets the diff scroll
    /// and asks for the commit's details.
    #[test]
    fn click_on_a_row_selects_it() {
        let mut app = list(30, "mouse-click-row");
        app.commit_diff_scroll = 7;
        app.commit_diff_info_scroll = 3;
        // Row 1 is the top border of the list; the first commit is on row 2.
        click(&mut app, 10, 2 + 4);
        assert_eq!(app.list_state.selected(), Some(4));
        assert_eq!((app.commit_diff_scroll, app.commit_diff_info_scroll), (0, 0));
        assert!(app.selected_stats_due_at.is_some(), "its details are asked for");
        click(&mut app, 99, 2);
        assert_eq!(app.list_state.selected(), Some(0), "the whole width of the row");
    }

    /// The row under the mouse is counted from the first row shown.
    #[test]
    fn click_selects_the_row_shown_there_in_a_scrolled_list() {
        let mut app = list(60, "mouse-click-scrolled");
        *app.list_state.offset_mut() = 20;
        app.list_state.select(Some(25));
        click(&mut app, 10, 2);
        assert_eq!(app.list_state.selected(), Some(20));
        click(&mut app, 10, 2 + 17);
        assert_eq!(app.list_state.selected(), Some(37), "the last row shown");
    }

    /// Borders, the empty part of the list, the details and the status line
    /// are no rows: the selection stays.
    #[test]
    fn click_beside_the_rows_selects_nothing() {
        let mut app = list(3, "mouse-click-nothing");
        app.list_state.select(Some(1));
        for (column, row) in [
            (10, 1),  // top border of the list
            (10, 5),  // inside the list, under the last commit
            (10, 20), // bottom border of the list
            (10, 24), // details pane
            (10, 29), // status line
        ] {
            click(&mut app, column, row);
            assert_eq!(app.list_state.selected(), Some(1), "({column}, {row})");
        }
        assert_eq!(app.commit_list_focus, CommitListFocus::List);
    }

    /// One notch moves the selection one row and stops at both ends; over
    /// the details and the status line it does nothing.
    #[test]
    fn wheel_over_the_list_moves_the_selection_one_row() {
        let mut app = list(3, "mouse-wheel-list");
        app.commit_diff_scroll = 4;
        wheel_down(&mut app, 10, 10);
        assert_eq!(app.list_state.selected(), Some(1));
        assert_eq!(app.commit_diff_scroll, 0);
        wheel_down(&mut app, 10, 10);
        wheel_down(&mut app, 10, 10);
        assert_eq!(app.list_state.selected(), Some(2), "stops at the last row");
        wheel_up(&mut app, 10, 10);
        assert_eq!(app.list_state.selected(), Some(1));
        wheel_up(&mut app, 10, 10);
        wheel_up(&mut app, 10, 10);
        assert_eq!(app.list_state.selected(), Some(0), "stops at the first row");
        // Over the details pane and the status line the wheel is no key.
        wheel_down(&mut app, 10, 25);
        wheel_down(&mut app, 10, 29);
        assert_eq!(app.list_state.selected(), Some(0));
    }

    /// The squash picker is the list with marks: click and wheel pick rows.
    #[test]
    fn click_and_wheel_work_in_the_squash_picker() {
        let mut app = list(6, "mouse-squash");
        press(&mut app, KeyCode::Char('C'));
        assert!(matches!(app.mode(), Mode::Squash));
        click(&mut app, 10, 2 + 3);
        assert_eq!(app.list_state.selected(), Some(3));
        wheel_down(&mut app, 10, 10);
        assert_eq!(app.list_state.selected(), Some(4));
        press(&mut app, KeyCode::Char(' '));
        assert!(app.squash.as_ref().unwrap().squash_set.contains(&4));
        assert_eq!(app.squash.as_ref().unwrap().base_idx, 0, "the base stays");
    }

    // ── Panes of the diff ────────────────────────────────────────────────

    /// With the diff pane shown a click focuses the pane it lands in;
    /// without it the focus never leaves the list.
    #[test]
    fn click_gives_the_focus_to_the_pane_under_it() {
        let mut app = list_with_diff(10, "mouse-focus");
        let (list_rect, _) = app.commit_list_regions().unwrap();
        let (info, patch) = app.commit_diff_regions().unwrap();
        let files = app.commit_files_region().unwrap();
        for (rect, focus) in [
            (info, CommitListFocus::DiffInfo),
            (patch, CommitListFocus::Diff),
            (files, CommitListFocus::Files),
            (list_rect, CommitListFocus::List),
        ] {
            let (column, row) = inside(rect);
            click(&mut app, column, row);
            assert_eq!(app.commit_list_focus, focus);
        }
        assert_eq!(app.list_state.selected(), Some(1), "the click in the list selected too");
        // Without the diff pane a click never moves the focus.
        let mut app = list(10, "mouse-focus-no-diff");
        click(&mut app, 80, 10);
        assert_eq!(app.commit_list_focus, CommitListFocus::List);
    }

    /// The wheel scrolls the pane it is over, three lines a notch, whatever
    /// has the focus; the selection stays.
    #[test]
    fn wheel_over_a_diff_pane_scrolls_that_pane() {
        let mut app = list_with_diff(10, "mouse-wheel-panes");
        app.list_state.select(Some(4));
        let (info, patch) = app.commit_diff_regions().unwrap();
        let (column, row) = inside(patch);
        wheel_down(&mut app, column, row);
        assert_eq!((app.commit_diff_scroll, app.commit_diff_info_scroll), (3, 0));
        wheel_down(&mut app, column, row);
        assert_eq!(app.commit_diff_scroll, 6);
        wheel_up(&mut app, column, row);
        assert_eq!(app.commit_diff_scroll, 3);
        wheel_up(&mut app, column, row);
        wheel_up(&mut app, column, row);
        assert_eq!(app.commit_diff_scroll, 0, "stops at the first line");

        let (column, row) = inside(info);
        wheel_down(&mut app, column, row);
        assert_eq!((app.commit_diff_scroll, app.commit_diff_info_scroll), (0, 3));
        wheel_up(&mut app, column, row);
        assert_eq!(app.commit_diff_info_scroll, 0);

        assert_eq!(app.list_state.selected(), Some(4));
        assert_eq!(app.commit_list_focus, CommitListFocus::List, "the wheel gives no focus");
    }

    /// Many wheel events between two frames (a fast trackpad) move a pane
    /// by a page at most: nothing is skipped unseen.
    #[test]
    fn wheel_burst_scrolls_a_page_at_most_between_two_frames() {
        let mut app = list_with_diff(10, "mouse-wheel-burst");
        let (_, patch) = app.commit_diff_regions().unwrap();
        let page = crate::app::layout::pane_page_step(patch);
        let (column, row) = inside(patch);
        for _ in 0..50 {
            wheel_down(&mut app, column, row);
        }
        assert_eq!(app.commit_diff_scroll, page);
    }

    /// A click on a file shows only its lines, "All files" shows all again;
    /// a click under the last file only takes the focus.
    #[test]
    fn click_in_the_files_column_picks_a_file() {
        let mut app = list_with_diff(10, "mouse-files");
        give_diff(&mut app);
        let files = app.commit_files_region().unwrap();
        // Inside the border: "All files", then the three files.
        click(&mut app, files.x + 2, files.y + 1 + 2);
        assert_eq!(app.commit_list_focus, CommitListFocus::Files);
        assert_eq!(app.diff_file_only(), Some(1), "the second file");
        assert_eq!(app.shown_diff_lines().unwrap().len(), 5, "only its lines");
        click(&mut app, files.x + 2, files.y + 1);
        assert_eq!(app.diff_file_only(), None, "All files");
        assert_eq!(app.shown_diff_lines().unwrap().len(), 15);
        assert_eq!(app.commit_diff_scroll, 5, "at the file that was shown");
        // Under the last file: the focus, no pick.
        click(&mut app, files.x + 2, files.y + 1 + 6);
        assert_eq!(app.diff_file_only(), None);
        assert_eq!(app.list_state.selected(), Some(0), "the list is untouched");
    }

    /// The wheel moves the picked file and stops at the last one; it gives
    /// no focus and leaves the list alone.
    #[test]
    fn wheel_over_the_files_column_moves_the_pick() {
        let mut app = list_with_diff(10, "mouse-files-wheel");
        give_diff(&mut app);
        let files = app.commit_files_region().unwrap();
        let (column, row) = inside(files);
        wheel_down(&mut app, column, row);
        assert_eq!(app.files_row(), 1);
        wheel_down(&mut app, column, row);
        wheel_down(&mut app, column, row);
        wheel_down(&mut app, column, row);
        assert_eq!(app.files_row(), 3, "stops at the last file");
        wheel_up(&mut app, column, row);
        assert_eq!(app.files_row(), 2);
        assert_eq!(app.commit_list_focus, CommitListFocus::List, "the wheel gives no focus");
        assert_eq!(app.list_state.selected(), Some(0));
    }

    /// Row 0: a click in the Details pane gives it the focus, the wheel
    /// scrolls its file list. For a commit the pane does neither.
    #[test]
    fn details_pane_takes_click_and_wheel_on_the_uncommitted_changes_row() {
        let mut app = list(5, "mouse-details");
        let files: Vec<crate::git::FileStatus> = (0..40)
            .map(|i| crate::git::FileStatus {
                path: format!("file-{i}.rs"),
                stage_state: crate::git::StageState::Unstaged,
                status_char: 'M',
            })
            .collect();
        app.set_working_tree(files);
        app.list_state.select(Some(0));
        let details = app.commit_details_region().unwrap();
        let (column, row) = inside(details);
        wheel_down(&mut app, column, row);
        assert_eq!(app.working_tree.details_scroll, 3);
        assert_eq!(app.commit_list_focus, CommitListFocus::List);
        wheel_up(&mut app, column, row);
        assert_eq!(app.working_tree.details_scroll, 0);
        click(&mut app, column, row);
        assert_eq!(app.commit_list_focus, CommitListFocus::Details);
        assert!(app.working_tree_selected(), "the selection stays on row 0");

        app.list_state.select(Some(2));
        app.commit_list_focus = CommitListFocus::List;
        click(&mut app, column, row);
        wheel_down(&mut app, column, row);
        assert_eq!(app.commit_list_focus, CommitListFocus::List);
        assert_eq!(app.working_tree.details_scroll, 0);
    }

    // ── Merge views ──────────────────────────────────────────────────────

    /// The column, on the title row of the list, where a click is `hit`.
    fn crumb_column(app: &App, hit: crate::app::layout::BreadcrumbHit) -> u16 {
        let (list_rect, _) = app.commit_list_regions().unwrap();
        (list_rect.x..list_rect.right())
            .find(|column| app.breadcrumb_click(*column, list_rect.y) == Some(hit))
            .unwrap_or_else(|| panic!("no {hit:?} in the title"))
    }

    /// Two merge views deep: a click on a level of the breadcrumb goes
    /// back to that level, a click on "Commits" to the whole list.
    #[test]
    fn click_on_the_breadcrumb_goes_back_to_that_level() {
        use crate::app::layout::BreadcrumbHit;
        //   0 head -> [1]; 1 M -> [4, 2]; 2 M -> [3, 5]; 3 -> [4]; 4 -> []; 5 -> [3]
        let commits = [vec![1], vec![4, 2], vec![3, 5], vec![4], vec![], vec![3]]
            .into_iter()
            .enumerate()
            .map(|(i, parents)| commit(i, parents))
            .collect();
        let mut app = app_with(commits, "mouse-breadcrumb");
        set_screen(100, 30);
        app.select_commit_idx(1);
        press(&mut app, KeyCode::Enter);
        app.select_commit_idx(2);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.drill_stack.len(), 2, "{:?}", app.status_message);
        let title = screen(&mut app, 100, 30)[1].clone();
        assert!(title.contains("Commits ▸ hash1"), "{title:?}");
        assert!(title.contains("▸ hash2"), "{title:?}");

        // On the level that is open: nothing changes.
        let column = crumb_column(&app, BreadcrumbHit::Segment(1));
        click(&mut app, column, 1);
        assert_eq!(app.drill_stack.len(), 2);
        let column = crumb_column(&app, BreadcrumbHit::Segment(0));
        click(&mut app, column, 1);
        assert_eq!(app.drill_stack.len(), 1);
        assert_eq!(app.drill_stack[0].merge_hash, "hash1");
        let column = crumb_column(&app, BreadcrumbHit::Root);
        click(&mut app, column, 1);
        assert!(app.drill_stack.is_empty());
        assert_eq!(app.visible.len(), 6);
        // Outside a merge view the title is no link.
        assert_eq!(app.breadcrumb_click(column, 1), None);
    }

    // ── Context menu ─────────────────────────────────────────────────────

    /// Right click on a commit: it is selected and the menu of the `.` key
    /// opens at the mouse.
    #[test]
    fn right_click_on_a_commit_selects_it_and_opens_the_menu_there() {
        let mut app = list(10, "mouse-menu-open");
        app.commit_diff_scroll = 3;
        assert!(!right_click(&mut app, 12, 2 + 5));
        assert_eq!(app.list_state.selected(), Some(5));
        assert_eq!(app.commit_diff_scroll, 0);
        let menu = app.context_menu.as_ref().unwrap();
        assert_eq!((menu.x, menu.y), (12, 7));
        assert_eq!(menu.actions, app.commit_list_context_actions(), "the menu of the . key");
        assert_eq!(menu.selected, 0);
    }

    /// In the info pane, the patch and the details of a commit the menu has
    /// the copy actions; in the patch its search comes first, and that
    /// entry opens the find bar.
    #[test]
    fn right_click_in_a_pane_of_the_commit_opens_the_copy_menu() {
        let mut app = list_with_diff(10, "mouse-menu-panes");
        app.list_state.select(Some(3));
        let (info, patch) = app.commit_diff_regions().unwrap();
        let details = app.commit_details_region().unwrap();
        for rect in [info, patch, details] {
            let (column, row) = inside(rect);
            right_click(&mut app, column, row);
            let menu = app.context_menu.take().expect("a menu");
            let mut actions = App::commit_copy_context_actions();
            if rect == patch {
                actions.splice(0..0, [ContextMenuAction::FindInDiff, ContextMenuAction::GoToLine]);
                actions.push(ContextMenuAction::HideDiffWords);
            }
            assert_eq!(menu.actions, actions);
            assert_eq!((menu.x, menu.y), (column, row));
        }
        let (column, row) = inside(patch);
        right_click(&mut app, column, row);
        app.execute_context_menu_action();
        assert!(app.diff_find_typing() && app.commit_list_focus == CommitListFocus::Diff);
        app.diff_look.find = Default::default();
        assert_eq!(app.list_state.selected(), Some(3));
    }

    /// Nothing to copy and nothing to paste into: no menu.
    #[test]
    fn right_click_opens_no_menu_where_there_is_nothing_to_offer() {
        let mut app = list(3, "mouse-menu-none");
        right_click(&mut app, 10, 10); // inside the list, under the commits
        assert!(app.context_menu.is_none());
        right_click(&mut app, 10, 29); // status line
        assert!(app.context_menu.is_none());
    }

    /// The row of the item with index `index` in the open menu.
    fn item_row(app: &App, index: usize) -> (u16, u16) {
        let rect = app.context_menu_rect().unwrap();
        let menu = app.context_menu.as_ref().unwrap();
        let row = (0..menu.content_line_count())
            .find(|row| menu.action_index_at_content_row(*row) == Some(index))
            .unwrap();
        let first = menu.first_row(usize::from(rect.height) - 2);
        (rect.x + 3, rect.y + 1 + (row - first) as u16)
    }

    /// A click on an item runs it and closes the menu; the list row under
    /// the menu is not clicked.
    #[test]
    fn click_on_a_menu_item_runs_it() {
        let mut app = list(10, "mouse-menu-run");
        right_click(&mut app, 12, 4);
        let at = app
            .context_menu
            .as_ref()
            .unwrap()
            .actions
            .iter()
            .position(|action| *action == ContextMenuAction::ViewDetails)
            .unwrap();
        let (column, row) = item_row(&app, at);
        assert!(!click(&mut app, column, row));
        assert!(app.context_menu.is_none());
        assert!(app.show_commit_diff, "View details ran");
        assert_eq!(app.list_state.selected(), Some(2), "no row was clicked through it");
    }

    /// The rows of the menu are where it is drawn: the item under the
    /// click is the one whose text is there.
    #[test]
    fn menu_items_are_drawn_on_the_rows_the_click_reads() {
        let mut app = list(10, "mouse-menu-drawn");
        right_click(&mut app, 12, 4);
        let actions = app.context_menu.as_ref().unwrap().actions.clone();
        let mut text = String::new();
        for (index, action) in actions.iter().enumerate() {
            // The menu is taller than the screen: it follows its cursor.
            app.context_menu.as_mut().unwrap().selected = index;
            let rows = screen(&mut app, 100, 30);
            let (_, row) = item_row(&app, index);
            assert!(
                rows[usize::from(row)].contains(action.label(false)),
                "{action:?} not on row {row}: {:?}",
                rows[usize::from(row)]
            );
            text.push_str(&rows.join("\n"));
        }
        assert!(text.contains(" Menu "));
        assert!(text.contains("- 1 [Copy hash]"));
        assert!(text.contains("── rewrites history "), "the fence above the rewriting items");
    }

    /// The line that fences the rewriting items off is no item.
    #[test]
    fn click_on_a_separator_of_the_menu_does_nothing() {
        let mut app = list(10, "mouse-menu-separator");
        right_click(&mut app, 12, 4);
        let rect = app.context_menu_rect().unwrap();
        let menu = app.context_menu.as_ref().unwrap();
        let separator = (0..menu.content_line_count())
            .find(|row| menu.action_index_at_content_row(*row).is_none())
            .expect("the menu has a separator");
        click(&mut app, rect.x + 3, rect.y + 1 + separator as u16);
        assert!(app.context_menu.is_some(), "still open");
        assert!(matches!(app.mode(), Mode::Normal));
        assert!(!app.show_commit_diff);
    }

    /// A click beside the menu closes it and is not a click on what is
    /// under it; the wheel does nothing while it is open.
    #[test]
    fn click_outside_the_menu_closes_it_only() {
        for button in [MouseButton::Left, MouseButton::Right] {
            let mut app = list(10, "mouse-menu-outside");
            right_click(&mut app, 12, 4);
            wheel_down(&mut app, 60, 10);
            assert!(app.context_menu.is_some());
            assert_eq!(app.list_state.selected(), Some(2));
            mouse(&mut app, MouseEventKind::Down(button), 90, 2 + 7);
            assert!(app.context_menu.is_none(), "{button:?}");
            assert_eq!(app.list_state.selected(), Some(2), "{button:?}");
        }
    }

    // ── The Files column: finding a file, its menu ───────────────────────

    /// Puts the entry `action` of the open menu under the cursor and runs it.
    fn choose(app: &mut App, action: ContextMenuAction) {
        let menu = app.context_menu.as_mut().expect("a menu is open");
        menu.selected = menu.actions.iter().position(|entry| *entry == action).expect("the entry is in the menu");
        app.execute_context_menu_action();
    }

    /// `/` in the Files column finds a file as it is typed; `n` / `N` go
    /// around the files found, `z` lists only those (keys and clicks then
    /// count the rows listed), `Z` drops the search, `Esc` in the bar
    /// puts back what was there.
    #[test]
    fn slash_in_the_files_column_finds_a_file() {
        let mut app = list_with_diff(10, "mouse-file-find");
        give_diff(&mut app);
        app.commit_list_focus = CommitListFocus::Files;
        // one.rs, two.rs, three.rs under "All files": `t` is in two of them.
        press(&mut app, KeyCode::Char('/'));
        assert!(app.file_find_typing());
        press(&mut app, KeyCode::Char('t'));
        assert_eq!(app.diff_file_only(), Some(1), "the first file found");
        press(&mut app, KeyCode::Enter);
        assert!(!app.file_find_typing() && matches!(app.mode(), Mode::Normal));
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.diff_file_only(), Some(2));
        press(&mut app, KeyCode::Char('n'));
        assert_eq!((app.diff_file_only(), app.diff_look.file_find.note), (Some(1), Some("from the top")));
        press(&mut app, KeyCode::Char('N'));
        assert_eq!((app.diff_file_only(), app.diff_look.file_find.note), (Some(2), Some("from the end")));

        // `z`: "All files", two.rs, three.rs.
        press(&mut app, KeyCode::Char('z'));
        let rows = screen(&mut app, 100, 30).join("\n");
        assert!(rows.contains("Files [2 / 3]") && rows.contains("find: t \u{b7} 2 \u{b7} z"), "{rows}");
        assert!(!rows.contains("one.rs +1"), "{rows}");
        press(&mut app, KeyCode::Up);
        assert_eq!(app.diff_file_only(), Some(1), "one row up of those listed");
        press(&mut app, KeyCode::Up);
        assert_eq!(app.diff_file_only(), None, "All files stays listed");
        let files = app.commit_files_region().unwrap();
        click(&mut app, files.x + 2, files.y + 1 + 2);
        assert_eq!(app.diff_file_only(), Some(2), "the third row listed is three.rs");
        wheel_up(&mut app, files.x + 2, files.y + 2);
        assert_eq!(app.diff_file_only(), Some(1));
        press(&mut app, KeyCode::Char('z'));
        assert!(!app.diff_look.file_find.only);

        // `Esc` in the bar: the search and the pick from before it.
        press(&mut app, KeyCode::Char('/'));
        press_all(&mut app, &[KeyCode::Char('o'), KeyCode::Char('n')]);
        assert_eq!(app.diff_file_only(), Some(0), "one.rs");
        press(&mut app, KeyCode::Esc);
        assert_eq!((app.diff_file_only(), app.diff_look.file_find.text.as_str()), (Some(1), "t"));
        // `Esc` on a search that is kept drops it, as `Z` does, and the
        // focus stays; the next `Esc` is the view's own.
        press(&mut app, KeyCode::Esc);
        assert!(!app.diff_look.file_find.active());
        assert_eq!(app.commit_list_focus, CommitListFocus::Files);
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.commit_list_focus, CommitListFocus::List);
        app.commit_list_focus = CommitListFocus::Files;
        // A search without a match moves nothing.
        press(&mut app, KeyCode::Char('/'));
        press_all(&mut app, &[KeyCode::Char('q'), KeyCode::Char('q')]);
        assert_eq!(app.diff_file_only(), Some(1));
    }

    /// A right click on a file of the Files column opens the menu of
    /// that file and leaves the pick alone; `.` opens it for the pick.
    /// "All files" has the search only.
    #[test]
    fn the_menu_of_a_file_is_about_the_file_under_the_click() {
        use ContextMenuAction::*;
        let mut app = list_with_diff(10, "mouse-file-menu");
        give_diff(&mut app);
        let files = app.commit_files_region().unwrap();
        right_click(&mut app, files.x + 2, files.y + 1 + 2);
        assert_eq!(app.diff_file_only(), None, "the pick stays");
        assert_eq!(app.menu_file.as_ref().map(|file| file.path.as_str()), Some("two.rs"));
        let actions = app.context_menu.as_ref().unwrap().actions.clone();
        for entry in [CopyFilePath, CopyFileName, CopyFileDiff, CopyDiff, FindFileInHistory, ShowOnlyFile, FindFile] {
            assert!(actions.contains(&entry), "{entry:?} in {actions:?}");
        }
        // The file's part of the diff, and the whole of it.
        let whole = app.diff_whole_lines().unwrap().len();
        choose(&mut app, CopyFileDiff);
        let said = app.status_message.clone().unwrap_or_default();
        assert!(said.contains("the diff of two.rs") || said.contains("unavailable"), "{said}");
        right_click(&mut app, files.x + 2, files.y + 1 + 2);
        choose(&mut app, CopyDiff);
        let said = app.status_message.clone().unwrap_or_default();
        assert!(said.contains(&format!("{whole} lines")) || said.contains("unavailable"), "{said}");
        right_click(&mut app, files.x + 2, files.y + 1 + 2);
        // No search is kept, and the file is not in a working tree.
        for entry in [FileFindNext, FileFindDrop, ShowAllFiles, StageFile, OpenInEditor] {
            assert!(!actions.contains(&entry), "{entry:?} in {actions:?}");
        }
        choose(&mut app, ShowOnlyFile);
        assert_eq!(app.diff_file_only(), Some(1));

        // `.` on the pick: it is shown alone, and a search is kept now.
        app.commit_list_focus = CommitListFocus::Files;
        app.diff_look.file_find.text = "t".into();
        press(&mut app, KeyCode::Char('.'));
        let menu = app.context_menu.as_ref().unwrap();
        assert_eq!((menu.x, menu.y), (files.x + 1, files.y + 1));
        let actions = menu.actions.clone();
        for entry in [ShowAllFiles, FindFile, FileFindNext, FileFindPrevious, FileFindOnly, FileFindDrop] {
            assert!(actions.contains(&entry), "{entry:?} in {actions:?}");
        }
        choose(&mut app, FileFindNext);
        assert_eq!(app.diff_file_only(), Some(2));
        press(&mut app, KeyCode::Char('.'));
        choose(&mut app, ShowAllFiles);
        assert_eq!(app.diff_file_only(), None);

        right_click(&mut app, files.x + 2, files.y + 1);
        let menu = app.context_menu.as_ref().unwrap();
        assert_eq!(menu.actions, [CopyDiff, FindFile, FileFindNext, FileFindPrevious, FileFindOnly, FileFindDrop]);
        assert_eq!(app.menu_file, None);
        choose(&mut app, FileFindDrop);
        assert!(!app.diff_look.file_find.active());

        // "Find this file in history": the File field of the search alone.
        right_click(&mut app, files.x + 2, files.y + 1 + 3);
        choose(&mut app, FindFileInHistory);
        let file = crate::app::features::search::SearchField::File.index();
        assert_eq!(app.search.values[file], "three.rs");
        assert_eq!(app.search.values.iter().filter(|value| !value.is_empty()).count(), 1);
    }

    /// The menu of the patch pane: its search (with the hops while one
    /// is kept) and `path:line` of the line under the click.
    #[test]
    fn the_menu_of_the_patch_knows_the_line_under_the_click() {
        use ContextMenuAction::*;
        let mut app = list_with_diff(10, "mouse-diff-menu");
        give_diff(&mut app);
        let (_, patch) = app.commit_diff_regions().unwrap();
        // The tenth line of the patch: `+line of two.rs`, line 1 of it.
        right_click(&mut app, patch.x + 2, patch.y + 1 + 9);
        let file = app.menu_file.clone().unwrap();
        assert_eq!((file.path.as_str(), file.line), ("two.rs", Some(1)));
        let actions = app.context_menu.take().unwrap().actions;
        assert_eq!(actions[..4], [FindInDiff, GoToLine, CopyFilePathLine, CopyFileDiff], "{actions:?}");
        // The commit list has "Copy diff/patch" for the whole of it.
        assert!(actions.contains(&CopyHash) && actions.contains(&CopyDiffPatch) && !actions.contains(&CopyDiff));
        // The last entry changes the setting, and names the other way then.
        for (entry, now) in [(HideDiffWords, false), (MarkDiffWords, true)] {
            right_click(&mut app, patch.x + 2, patch.y + 1);
            assert_eq!(app.context_menu.as_ref().unwrap().actions.last(), Some(&entry));
            choose(&mut app, entry);
            assert_eq!(app.settings.resolved.diff_changed_words, Some(now));
        }
        // A header is no line of the file; a search that is kept can hop.
        app.diff_look.find.text = "line".into();
        right_click(&mut app, patch.x + 2, patch.y + 1);
        let actions = app.context_menu.take().unwrap().actions;
        assert_eq!(
            actions[..8],
            [FindInDiff, GoToLine, DiffFindNext, DiffFindPrevious, DiffFindOnly, DiffFindDrop, CopyFileDiff, CopyHash],
            "{actions:?}"
        );
    }

    /// The menu is moved back onto the screen when it is opened near the
    /// right or the bottom edge.
    #[test]
    fn menu_opened_at_the_edge_stays_on_the_screen() {
        let mut app = list(30, "mouse-menu-edge");
        right_click(&mut app, 99, 2 + 17);
        let rect = app.context_menu_rect().unwrap();
        assert!(rect.right() <= 100 && rect.bottom() <= 30, "{rect:?}");
        assert_eq!(rect.height, 30, "taller than the screen");
        let text = screen(&mut app, 100, 30).join("\n");
        assert!(text.contains("\u{2193} more") && !text.contains("Reset branch to here"), "{text}");
        // The wheel goes to the end; a click there runs what is drawn.
        for _ in 0..30 {
            mouse(&mut app, MouseEventKind::ScrollDown, rect.x + 3, rect.y + 3);
        }
        let text = screen(&mut app, 100, 30).join("\n");
        assert!(text.contains("\u{2191} more") && text.contains("Reset branch to here"), "{text}");
        assert!(!text.contains("\u{2193} more"), "{text}");
        let actions = app.context_menu.as_ref().unwrap().actions.clone();
        let at = actions.iter().position(|action| *action == ContextMenuAction::CompareMark).unwrap();
        let (column, row) = item_row(&app, at);
        click(&mut app, column, row);
        assert!(app.context_menu.is_none() && app.compare_mark.is_some());
    }

    // ── Resizing panes ───────────────────────────────────────────────────

    /// The mouse moved to that cell with the left button held.
    fn drag(app: &mut App, column: u16, row: u16) {
        mouse(app, MouseEventKind::Drag(MouseButton::Left), column, row);
    }

    /// The left button let go at that cell.
    fn release(app: &mut App, column: u16, row: u16) {
        mouse(app, MouseEventKind::Up(MouseButton::Left), column, row);
    }

    /// Dragging the list/diff border sets the list width in percent, kept
    /// between 15 and 85; it selects no row and no text.
    #[test]
    fn dragging_the_border_between_list_and_diff_resizes_them() {
        let mut app = list_with_diff(10, "mouse-resize-list");
        app.list_state.select(Some(3));
        let (_, diff) = app.commit_list_regions().unwrap();
        assert_eq!(diff.x, 40, "40 % of 100 columns");
        click(&mut app, diff.x, 10);
        assert_eq!(app.resize_drag, Some(ResizeTarget::ListDiff));
        assert_eq!(app.list_state.selected(), Some(3), "the press selects no row");
        drag(&mut app, 60, 12);
        assert_eq!(app.splits.list_pct, 60);
        assert_eq!(app.commit_list_regions().unwrap().1.x, 60);
        drag(&mut app, 2, 12);
        assert_eq!(app.splits.list_pct, 15, "the list keeps 15 %");
        drag(&mut app, 99, 12);
        assert_eq!(app.splits.list_pct, 85, "and the diff 15 %");
        release(&mut app, 99, 12);
        assert_eq!(app.resize_drag, None);
        assert!(app.text_selection.is_none(), "a resize selects no text");
        // After the release a drag resizes nothing.
        drag(&mut app, 50, 12);
        assert_eq!(app.splits.list_pct, 85);
        // The last column of the list is the border too.
        let (_, diff) = app.commit_list_regions().unwrap();
        click(&mut app, diff.x - 1, 10);
        assert_eq!(app.resize_drag, Some(ResizeTarget::ListDiff));
    }

    /// The border under the info pane sets its height in percent of the
    /// list's rows; it can be grabbed over the Files column too.
    #[test]
    fn dragging_the_border_under_the_info_pane_resizes_it() {
        let mut app = list_with_diff(10, "mouse-resize-info");
        let (list_rect, _) = app.commit_list_regions().unwrap();
        let (_, patch) = app.commit_diff_regions().unwrap();
        click(&mut app, patch.x + 5, patch.y);
        assert_eq!(app.resize_drag, Some(ResizeTarget::InfoPatch));
        drag(&mut app, patch.x + 5, list_rect.y + 15);
        assert_eq!(app.splits.diff_info_pct, 75, "15 of the 20 rows");
        // Over the Files column the same border is grabbed.
        release(&mut app, 0, 0);
        let files = app.commit_files_region().unwrap();
        click(&mut app, files.x + 3, files.y);
        assert_eq!(app.resize_drag, Some(ResizeTarget::InfoPatch));
    }

    /// The right border of the Files column sets its width in percent of
    /// the diff column.
    #[test]
    fn dragging_the_border_of_the_files_column_resizes_it() {
        let mut app = list_with_diff(10, "mouse-resize-files");
        let (_, diff) = app.commit_list_regions().unwrap();
        let files = app.commit_files_region().unwrap();
        click(&mut app, files.right(), files.y + 3);
        assert_eq!(app.resize_drag, Some(ResizeTarget::FilesPatch));
        drag(&mut app, diff.x + 30, files.y + 3);
        assert_eq!(app.splits.files_pct, 50, "30 of the 60 columns");
        assert_eq!(app.commit_list_focus, CommitListFocus::List, "no pane was clicked");
    }

    /// The top border of the details sets their height, kept between 3 and
    /// 20 rows.
    #[test]
    fn dragging_the_top_of_the_details_resizes_them() {
        let mut app = list(10, "mouse-resize-details");
        let details = app.commit_details_region().unwrap();
        assert_eq!((details.y, details.height), (21, 8));
        click(&mut app, 30, details.y);
        assert_eq!(app.resize_drag, Some(ResizeTarget::DetailsTop));
        drag(&mut app, 30, 17);
        assert_eq!(app.splits.details_height, 12);
        assert_eq!(app.commit_details_region().unwrap().y, 17);
        drag(&mut app, 30, 28);
        assert_eq!(app.splits.details_height, 3, "three rows at least");
        drag(&mut app, 30, 1);
        assert_eq!(app.splits.details_height, 20, "twenty at most");
        release(&mut app, 30, 1);
        assert_eq!(app.resize_drag, None);
    }

    // ── Selecting text ───────────────────────────────────────────────────

    /// A drag selects the text it runs over; the text is read from what is
    /// drawn.
    #[test]
    fn dragging_selects_the_text_under_it() {
        let mut app = list(5, "mouse-select-drag");
        let rows = screen(&mut app, 100, 30);
        let row = rows.iter().position(|row| row.contains("subject-2")).unwrap();
        let byte = rows[row].find("subject-2").unwrap();
        let column = rows[row][..byte].chars().count() as u16;
        click(&mut app, column, row as u16);
        assert!(app.text_selection.is_none(), "a click selects no text");
        drag(&mut app, column + 6, row as u16);
        assert!(app.text_selection.is_some());
        release(&mut app, column + 8, row as u16);
        screen(&mut app, 100, 30);
        assert_eq!(app.text_selection.as_ref().unwrap().text, "subject-2");
        assert_eq!(app.list_state.selected(), Some(2), "the press selected the row");

        // What is selected is drawn highlighted.
        let buffer = draw(&mut app, 100, 30);
        assert_eq!(buffer[(column, row as u16)].bg, crate::ui::helpers::MUTED);
        assert_ne!(buffer[(column + 9, row as u16)].bg, crate::ui::helpers::MUTED);

        // A click elsewhere drops the selection.
        click(&mut app, 5, 2);
        assert!(app.text_selection.is_none());
    }

    /// A drag stays inside the pane it started in.
    #[test]
    fn selection_does_not_leave_its_pane() {
        let mut app = list_with_diff(5, "mouse-select-pane");
        screen(&mut app, 100, 30);
        let (list_rect, _) = app.commit_list_regions().unwrap();
        click(&mut app, list_rect.x + 12, 2);
        drag(&mut app, 90, 2);
        release(&mut app, 90, 2);
        let buffer = draw(&mut app, 100, 30);
        let selection = app.text_selection.as_ref().unwrap();
        assert_eq!(selection.panel_end_column, list_rect.right() - 2);
        assert_eq!(buffer[(list_rect.right() - 2, 2)].bg, crate::ui::helpers::MUTED);
        assert_ne!(buffer[(list_rect.right() + 3, 2)].bg, crate::ui::helpers::MUTED);
        assert!(!selection.text.contains('│'), "{:?}", selection.text);
    }

    /// Double click: the word. Each further click there takes more: the
    /// next word, the rest of the row, the rest of the pane, the whole pane.
    #[test]
    fn double_click_selects_a_word_and_further_clicks_take_more() {
        let mut app = list(5, "mouse-select-word");
        let rows = screen(&mut app, 100, 30);
        let row = rows.iter().position(|row| row.contains("hash3")).unwrap() as u16;
        let byte = rows[usize::from(row)].find("hash3").unwrap();
        let column = rows[usize::from(row)][..byte].chars().count() as u16 + 2;
        let click_again = |app: &mut App| -> String {
            click(app, column, row);
            screen(app, 100, 30);
            app.text_selection
                .as_ref()
                .map(|selection| selection.text.clone())
                .unwrap_or_default()
        };
        assert_eq!(click_again(&mut app), "", "one click selects no text");
        assert_eq!(app.list_state.selected(), Some(3), "it selects the row");
        assert_eq!(click_again(&mut app), "hash3", "the word");
        let two_words = click_again(&mut app);
        assert!(
            two_words.starts_with("hash3 ") && !two_words.contains("subject"),
            "the next word too: {two_words:?}"
        );
        let to_row_end = click_again(&mut app);
        assert!(
            to_row_end.starts_with(&two_words) && to_row_end.ends_with("subject-3"),
            "to the end of the row: {to_row_end:?}"
        );
        let to_pane_end = click_again(&mut app);
        assert!(
            to_pane_end.ends_with("subject-4") && !to_pane_end.contains("subject-2"),
            "to the end of the pane: {to_pane_end:?}"
        );
        let whole_pane = click_again(&mut app);
        assert!(
            whole_pane.starts_with("hash0 ") && whole_pane.ends_with("subject-4"),
            "the whole pane: {whole_pane:?}"
        );
        assert_eq!(whole_pane.lines().count(), 5, "one line a commit");
        assert_eq!(click_again(&mut app), whole_pane, "nothing more to take");
        assert_eq!(app.list_state.selected(), Some(3));
        // Esc drops the selection.
        press(&mut app, KeyCode::Esc);
        assert!(app.text_selection.is_none());
    }

    /// A double click is Enter where Enter does something: on the
    /// "Uncommitted changes" row it opens staging, on a merge its merge
    /// view. (On a plain commit it selects the word: the test above.)
    #[test]
    fn double_click_on_a_row_is_enter() {
        let mut app = app_with(merge_chain(), "mouse-double-merge");
        set_screen(100, 30);
        let merge = app.commits.iter().position(|commit| commit.is_merge).unwrap();
        app.select_commit_idx(merge);
        let row = 2 + app.list_state.selected().unwrap() as u16 - app.list_state.offset() as u16;
        click(&mut app, 10, row);
        assert!(app.drill_stack.is_empty(), "one click only selects");
        click(&mut app, 10, row);
        assert_eq!(app.drill_stack.len(), 1, "the merge view");
        assert!(app.text_selection.is_none());
        click(&mut app, 10, row);
        assert_eq!(app.drill_stack.len(), 1, "a third click starts over");

        let mut app = list(5, "mouse-double-worktree");
        app.working_tree.files = crate::app::features::commit_list::testing::dirty_files();
        app.rebuild_visible();
        app.list_state.select(Some(1));
        click(&mut app, 10, 2);
        assert!(app.working_tree_selected());
        assert!(matches!(app.mode(), Mode::Normal));
        click(&mut app, 10, 2);
        // No repository behind this app: staging says why it cannot
        // open, which only Enter does.
        assert!(
            matches!(app.mode(), Mode::Staging) || app.status_message.is_some(),
            "Enter was pressed"
        );
    }

    /// How a diff is shown, by key and wheel: `~` wraps, `#` numbers,
    /// `Shift+→` / `)` / the sideways wheel move it, `$` / `^` go to the
    /// end / the start. Only with a diff on screen, and not sideways
    /// while lines are wrapped.
    #[test]
    fn keys_and_wheel_change_how_the_diff_is_shown() {
        let with = |code, modifiers| crossterm::event::KeyEvent::new(code, modifiers);
        let mut app = list_with_diff(5, "mouse-diff-look");
        give_diff(&mut app);
        let long = format!("+{}", "0123456789".repeat(20));
        let hash = app.selected_commit().unwrap().hash.clone();
        // First, so that it is on screen: the sideways position stops at
        // the longest line that is shown.
        app.commit_diff_cache.get_mut(&hash).unwrap().insert(0, long.clone());
        let shift = |app: &mut App| {
            screen(app, 100, 30);
            app.diff_look.shift
        };
        assert_eq!(shift(&mut app), 0);
        app.process_key(with(KeyCode::Right, KeyModifiers::SHIFT));
        assert_eq!(shift(&mut app), 8, "Shift+Right");
        assert!(matches!(app.mode(), Mode::Normal), "not the next view");
        press(&mut app, KeyCode::Char(')'));
        assert_eq!(shift(&mut app), 16);
        press(&mut app, KeyCode::Char('('));
        app.process_key(with(KeyCode::Left, KeyModifiers::SHIFT));
        assert_eq!(shift(&mut app), 0);
        press(&mut app, KeyCode::Char('('));
        assert_eq!(shift(&mut app), 0, "stops at the first column");
        mouse(&mut app, MouseEventKind::ScrollRight, 70, 20);
        assert_eq!(shift(&mut app), 8, "the sideways wheel");
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: 70,
            row: 20,
            modifiers: KeyModifiers::SHIFT,
        });
        assert_eq!(shift(&mut app), 0, "Shift + wheel");
        press(&mut app, KeyCode::Char('$'));
        let end = shift(&mut app);
        assert!(end > 100, "the end of the long line: {end}");
        let rows = screen(&mut app, 100, 30).join("\n");
        assert!(rows.contains("0123456789\u{2502}"), "its last characters at the border");
        assert!(rows.contains(&format!("\u{2039} col {}", end + 1)), "{rows}");
        press(&mut app, KeyCode::Char('^'));
        assert_eq!(shift(&mut app), 0);
        app.process_key(with(KeyCode::End, KeyModifiers::SHIFT));
        assert_eq!(shift(&mut app), end, "Shift+End");
        app.process_key(with(KeyCode::Home, KeyModifiers::SHIFT));
        assert_eq!(shift(&mut app), 0, "Shift+Home");

        // Line numbers: shown unless the setting says no; `#` changes it.
        let rows = screen(&mut app, 100, 30).join("\n");
        assert!(rows.contains("      1 +line of one.rs"), "{rows}");
        press(&mut app, KeyCode::Char('#'));
        assert_eq!(app.settings.resolved.diff_line_numbers, Some(false));
        let rows = screen(&mut app, 100, 30).join("\n");
        assert!(rows.contains("\u{2502} +line of one.rs"), "no numbers: {rows}");
        press(&mut app, KeyCode::Char('#'));
        assert_eq!(app.settings.resolved.diff_line_numbers, Some(true));

        // Wrapping: a setting, changed by `~`; nothing moves sideways then.
        press(&mut app, KeyCode::Char('~'));
        assert_eq!(app.settings.resolved.diff_wrap, Some(true));
        let rows = screen(&mut app, 100, 30).join("\n");
        assert!(rows.contains('\u{21aa}'), "the long line goes on in the next row");
        press(&mut app, KeyCode::Char(')'));
        assert_eq!(shift(&mut app), 0);
        assert!(app.status_message.as_deref().is_some_and(|said| said.contains("wrapped")));
        press(&mut app, KeyCode::Char('~'));
        assert_eq!(app.settings.resolved.diff_wrap, Some(false));

        // No diff pane: the keys are not taken.
        app.show_commit_diff = false;
        press(&mut app, KeyCode::Char('~'));
        press(&mut app, KeyCode::Char('#'));
        assert_eq!(
            (app.settings.resolved.diff_wrap, app.settings.resolved.diff_line_numbers),
            (Some(false), Some(true))
        );
        // Typed into the search they are text.
        app.show_commit_diff = true;
        press(&mut app, KeyCode::Char('/'));
        press(&mut app, KeyCode::Char('#'));
        assert_eq!(app.settings.resolved.diff_line_numbers, Some(true));
        assert!(app.search.value(crate::app::SearchField::Quick).contains('#'));
    }

    /// A selection by the mouse starts after the line numbers of a diff:
    /// they are no text.
    #[test]
    fn a_selection_in_a_diff_leaves_the_line_numbers_out() {
        let mut app = list_with_diff(5, "mouse-diff-gutter");
        give_diff(&mut app);
        // Line numbers are on unless the settings say no.
        screen(&mut app, 100, 30);
        let (_, diff) = app.commit_diff_regions().unwrap();
        let gutter = app.diff_look.gutter;
        assert!(gutter >= 8);
        let (left, ..) = app.text_selection_panel_bounds(diff.x + 2, diff.y + 2).unwrap();
        assert_eq!(left, diff.x + 1 + gutter);
        // The commit list beside it is not a diff: from its border on.
        let (list, _) = app.commit_list_regions().unwrap();
        let (left, ..) = app.text_selection_panel_bounds(list.x + 2, list.y + 2).unwrap();
        assert_eq!(left, list.x + 1);
    }

    /// With text selected the right click offers to copy it, first.
    #[test]
    fn right_click_with_a_selection_offers_to_copy_it() {
        let mut app = list(5, "mouse-select-menu");
        app.text_selection = Some(crate::app::models::TextSelection {
            text: "picked".into(),
            ..Default::default()
        });
        right_click(&mut app, 10, 29);
        let menu = app.context_menu.as_ref().unwrap();
        assert_eq!(menu.actions, vec![ContextMenuAction::CopySelection]);
        // Beside the menu: it closes, the selection stays.
        right_click(&mut app, 50, 15);
        assert!(app.context_menu.is_none() && app.text_selection.is_some());
        right_click(&mut app, 12, 3);
        let menu = app.context_menu.as_ref().unwrap();
        assert_eq!(menu.actions[0], ContextMenuAction::CopySelection);
        assert_eq!(menu.actions[1], ContextMenuAction::CopyHash);
        assert_eq!(menu.shortcut_for(0), 0, "0 copies the selection");
        assert_eq!(menu.shortcut_for(1), 1, "the other numbers stay");
    }

    // ── Help popup ───────────────────────────────────────────────────────

    /// Ten commits, the fifth selected, with the help of the list open.
    fn list_with_help(name: &str) -> App {
        let mut app = list(10, name);
        app.list_state.select(Some(4));
        press(&mut app, KeyCode::Char('h'));
        assert!(app.show_help);
        app
    }

    /// [X] and [ OK ] close the help; the list behind is not clicked.
    #[test]
    fn click_on_the_close_controls_of_the_help_closes_it() {
        use crate::app::layout::{help_close_rect, help_ok_rect};
        for control in [help_close_rect, help_ok_rect] {
            let mut app = list_with_help("mouse-help-close");
            let rect = control(app.help_popup_rect().unwrap());
            // Its last cell: the whole control is the button.
            assert!(!click(&mut app, rect.right() - 1, rect.y));
            assert!(!app.show_help);
            assert_eq!(app.list_state.selected(), Some(4));
        }
    }

    /// Clicks on the help text or its border do nothing, right clicks too.
    #[test]
    fn click_inside_the_help_text_keeps_it_open() {
        let mut app = list_with_help("mouse-help-inside");
        let popup = app.help_popup_rect().unwrap();
        click(&mut app, popup.x + 5, popup.y + 4);
        right_click(&mut app, popup.x + 5, popup.y + 4);
        assert!(app.show_help);
        // The top border beside [X] is inside too.
        click(&mut app, popup.x + 1, popup.y);
        assert!(app.show_help);
        assert!(app.context_menu.is_none());
    }

    /// A click beside the popup closes it and is not a click on the list.
    #[test]
    fn click_outside_the_help_closes_it_only() {
        let mut app = list_with_help("mouse-help-outside");
        let popup = app.help_popup_rect().unwrap();
        assert!(popup.x > 3, "there is a list row left of the popup");
        click(&mut app, 2, 2 + 1);
        assert!(!app.show_help);
        assert_eq!(app.list_state.selected(), Some(4), "row 1 was not selected");
        // The next click is the list's again.
        click(&mut app, 2, 2 + 1);
        assert_eq!(app.list_state.selected(), Some(1));
    }

    /// The wheel scrolls the help, three lines a notch, between its first
    /// and its last line; the list behind does not move.
    #[test]
    fn wheel_scrolls_the_help() {
        let mut app = list_with_help("mouse-help-wheel");
        let popup = app.help_popup_rect().unwrap();
        let last = crate::app::layout::help_max_scroll(app.help_lines().len(), popup);
        assert!(last > 20);
        wheel_down(&mut app, 50, 15);
        assert_eq!(app.help_scroll, 3);
        wheel_up(&mut app, 50, 15);
        wheel_up(&mut app, 50, 15);
        assert_eq!(app.help_scroll, 0, "stops at the first line");
        // To the end: a frame is drawn between the notches, as on screen.
        for _ in 0..last {
            wheel_down(&mut app, 50, 15);
            draw(&mut app, 100, 30);
        }
        assert_eq!(app.help_scroll, last, "stops at the last line");
        let text = rows_of(&draw(&mut app, 100, 30)).join("\n");
        assert!(text.contains("that were selected when the shell was started"));
        assert_eq!(app.list_state.selected(), Some(4));
        // Outside the popup the wheel scrolls it as well.
        wheel_up(&mut app, 1, 1);
        assert_eq!(app.help_scroll, last - 3);
    }

    // ── Popups over the list ─────────────────────────────────────────────

    /// "Repository switched": a click beside the button and the wheel do
    /// nothing, here and behind; a click on Close closes it.
    #[test]
    fn the_switched_popup_closes_on_a_click_on_its_button() {
        let mut app = list(10, "mouse-switched");
        app.switched_notice = Some(crate::app::features::repos::SwitchedNotice {
            from_name: "one".into(),
            from_path: "/one".into(),
            to_path: "/two".into(),
            branch: None,
        });
        let (_, ok) = crate::app::layout::switched_popup_rects_in(ratatui::layout::Rect::new(0, 0, 100, 30));
        wheel_down(&mut app, 10, 10);
        click(&mut app, 10, 2 + 5);
        click(&mut app, ok.right(), ok.y);
        assert!(app.switched_notice.is_some());
        assert_eq!(app.list_state.selected(), Some(0));
        click(&mut app, ok.x, ok.y);
        assert!(app.switched_notice.is_none());
    }

    /// Under About, a click closes About and nothing else; the wheel does
    /// nothing.
    #[test]
    fn about_closes_on_a_click_and_takes_the_wheel() {
        let mut app = list(10, "mouse-about");
        app.show_about = true;
        wheel_down(&mut app, 10, 10);
        assert!(app.show_about);
        assert_eq!(app.list_state.selected(), Some(0));
        click(&mut app, 10, 2 + 5);
        assert!(!app.show_about);
        assert_eq!(app.list_state.selected(), Some(0));
    }

    /// The edit form: a click beside it cancels, a click on it does not.
    #[test]
    fn click_outside_the_edit_form_cancels_it() {
        let mut app = list(10, "mouse-edit");
        app.list_state.select(Some(2));
        press(&mut app, KeyCode::Char('e'));
        let popup = app.edit_popup_rect().unwrap();
        click(&mut app, popup.x + 2, popup.y + 2);
        assert!(matches!(app.mode(), Mode::Edit));
        wheel_down(&mut app, 1, 10);
        assert_eq!(app.list_state.selected(), Some(2), "the list is behind a popup");
        click(&mut app, 0, 2 + 6);
        assert!(matches!(app.mode(), Mode::Normal));
        assert!(app.edit.is_none());
        assert_eq!(app.list_state.selected(), Some(2), "no row was clicked");
    }

    /// A click beside the search popup closes it and selects no row.
    #[test]
    fn click_outside_the_search_popup_cancels_the_search() {
        let mut app = list(10, "mouse-search");
        app.list_state.select(Some(2));
        press_all(&mut app, &[KeyCode::Char('/'), KeyCode::Char('x')]);
        let popup = app.search_popup_rect().unwrap();
        assert!(popup.y > 0);
        click(&mut app, 0, 29);
        assert!(matches!(app.mode(), Mode::Normal));
        assert_eq!(app.list_state.selected(), Some(2));
    }

    /// A question: its buttons answer, a click beside it is Esc (no).
    #[test]
    fn clicks_answer_a_confirm_popup() {
        let ask = |name: &str| {
            let mut app = list(10, name);
            app.nav.push(Mode::Confirm(ConfirmAction::Quit, false));
            let rects = app.confirm_popup_button_rects().unwrap();
            (app, rects)
        };
        let (mut app, (_, yes, _)) = ask("mouse-confirm-yes");
        assert!(click(&mut app, yes.x + 1, yes.y), "Yes on Quit quits");

        let (mut app, (_, _, no)) = ask("mouse-confirm-no");
        assert!(!click(&mut app, no.x + 1, no.y));
        assert!(matches!(app.mode(), Mode::Normal));

        let (mut app, (popup, _, _)) = ask("mouse-confirm-outside");
        assert!(!click(&mut app, popup.x + 1, popup.y + 1), "on the popup: nothing");
        assert!(matches!(app.mode(), Mode::Confirm(..)));
        assert!(!right_click(&mut app, yes_far(popup).0, yes_far(popup).1));
        assert!(matches!(app.mode(), Mode::Normal), "beside it: Esc");
        assert_eq!(app.list_state.selected(), Some(0));
    }

    /// A point well outside `popup`.
    fn yes_far(popup: Rect) -> (u16, u16) {
        (popup.x.saturating_sub(3), popup.y.saturating_sub(2))
    }

    /// The squash message editor: Cancel goes back to the picker, Save asks
    /// before anything is rewritten, a click beside the popup is Esc.
    #[test]
    fn clicks_press_the_buttons_of_the_squash_message_editor() {
        let editor = |name: &str| {
            let mut app = list(5, name);
            app.yes = false;
            press_all(
                &mut app,
                &[
                    KeyCode::Char('C'),
                    KeyCode::Down,
                    KeyCode::Char(' '),
                    KeyCode::Enter,
                ],
            );
            assert!(matches!(app.mode(), Mode::SquashMessage));
            let rects = app.multiline_editor_button_rects().unwrap();
            (app, rects)
        };
        let (mut app, (_, save, _)) = editor("mouse-editor-save");
        click(&mut app, save.x + 1, save.y);
        match app.mode() {
            Mode::Confirm(ConfirmAction::Squash { squash_hashes, .. }, false) => {
                assert_eq!(squash_hashes, &vec!["hash1".to_string()]);
            }
            other => panic!("Save should ask: {other:?}"),
        }

        let (mut app, (_, _, cancel)) = editor("mouse-editor-cancel");
        click(&mut app, cancel.x + 1, cancel.y);
        assert!(matches!(app.mode(), Mode::Squash));
        assert!(app.squash_msg.is_none());
        assert_eq!(app.selected_commit_index(), Some(0), "on the base again");

        // The wheel moves the cursor a line, and stops at both ends.
        let (mut app, (popup, _, _)) = editor("mouse-editor-wheel");
        let line = |app: &App| app.squash_msg.as_ref().unwrap().editor.cursor_line;
        let last = app.squash_msg.as_ref().unwrap().editor.lines.len() - 1;
        assert!(last > 0, "two messages, two lines");
        let start = line(&app);
        for _ in 0..last + 2 {
            wheel_down(&mut app, popup.x + 3, popup.y + 2);
        }
        assert_eq!(line(&app), last);
        wheel_up(&mut app, popup.x + 3, popup.y + 2);
        assert_eq!(line(&app), last - 1);
        assert!(start <= last);
        assert!(matches!(app.mode(), Mode::SquashMessage));

        let (mut app, (popup, _, _)) = editor("mouse-editor-outside");
        click(&mut app, popup.x + 3, popup.y + 2);
        assert!(matches!(app.mode(), Mode::SquashMessage), "inside: nothing");
        click(&mut app, 0, 0);
        assert!(matches!(app.mode(), Mode::Squash), "beside it: cancel");
    }

    /// The "… hidden" row of a collapsed branch is a row like the others
    /// for the wheel and the click; it has no menu.
    #[test]
    fn hidden_commits_row_takes_wheel_and_click_but_has_no_menu() {
        let mut app = app_with(merge_chain(), "mouse-merge-chain");
        set_screen(100, 30);
        app.select_commit_idx(1);
        press(&mut app, KeyCode::Char(' '));
        // 0, 1, [2 hidden], 4, 5: the hidden row is a row like the others.
        wheel_down(&mut app, 10, 5);
        assert_eq!(app.list_state.selected(), Some(2));
        assert_eq!(app.selected_commit_index(), None);
        click(&mut app, 10, 2 + 3);
        assert_eq!(app.selected_commit_index(), Some(4));
        // A right click on the hidden row selects it; no commit, no menu.
        right_click(&mut app, 10, 2 + 2);
        assert_eq!(app.list_state.selected(), Some(2));
        assert!(app.context_menu.is_none());
    }
}

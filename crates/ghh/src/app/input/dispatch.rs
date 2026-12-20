//! Global key dispatch plus handlers for the commit list, confirm popup and
//! debugger. Editor-style popups have their own handlers in their modules.
//! The overlays that are no mode of their own (context menu, About, help)
//! take their keys here too, before the mode is asked.

use crate::app::App;
use crate::app::models::{CommitListFocus, ConfirmAction, Mode};
use crate::events::{AppEvent, EventTime, format_key_event};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// The debugger key for the tests, as Ctrl+J.
#[cfg(test)]
pub(crate) const DEBUGGER_KEY: KeyEvent = KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL);

/// The debugger key: Ctrl+J or Ctrl+Shift+J, both the same. A terminal
/// without the kitty keyboard protocol cannot tell them apart anyway.
fn is_debugger_key(key: KeyEvent) -> bool {
    matches!(key.code, KeyCode::Char('j' | 'J')) && key.modifiers.contains(KeyModifiers::CONTROL)
}

impl App {
    /// Enhanced key handler: emits KeyPress + ScreenChange events around the dispatch.
    /// Call this from the event loop instead of `handle_key` directly.
    pub fn process_key(&mut self, key: crossterm::event::KeyEvent) -> bool {
        self.note_view_status();
        let screen_before = self.current_screen();
        // Don't log key presses while the debugger itself is open — it would
        // flood the log with navigation noise.
        // Nor what is typed into the shell: a password may be among it.
        if !matches!(self.mode(), Mode::Debugger) && !self.shell_shown() {
            self.event_bus.emit(AppEvent::KeyPress {
                display: format_key_event(key),
                screen: screen_before.clone(),
                at: EventTime::now(),
            });
        }
        // This key answers "Quit ghh?": it must not be asked about again.
        let answering_quit = matches!(self.mode(), Mode::Confirm(ConfirmAction::Quit, _));
        let should_quit = self.handle_key(key) || std::mem::take(&mut self.quit_now);
        // A file is being staged beside the UI: the first quit key is
        // held back and says so, the second stops the job and quits.
        let should_quit = should_quit && !self.staging_job_holds_quit();
        // Another ghh saved its session since this one started: that
        // question comes instead of the plain one below, and its answer
        // is the answer to both.
        let asked = self.session_guard.as_ref().is_some_and(|guard| guard.answer.is_some());
        if should_quit
            && !asked
            && !key.modifiers.contains(KeyModifiers::CONTROL)
            && !answering_quit
            && self.ask_about_session_conflict(None)
        {
            return false;
        }
        // `confirm_quit`: q asks first. Ctrl+C never does, and the answer
        // to the question itself is not asked about again.
        let should_quit = if should_quit
            && self.confirm_quit
            && !key.modifiers.contains(KeyModifiers::CONTROL)
            && !answering_quit
            && !asked
        {
            self.nav.push(Mode::Confirm(ConfirmAction::Quit, true));
            false
        } else {
            should_quit
        };
        self.follow_view_status();
        self.follow_hints_pane();
        let screen_after = self.current_screen();
        if screen_before != screen_after {
            self.event_bus.emit(AppEvent::ScreenChange {
                from: screen_before,
                to: screen_after,
                at: EventTime::now(),
            });
        }
        should_quit
    }

    /// A popup or an editor that ends in a change of the repository is
    /// open: a confirm, a choice, the commit and squash editors, moving.
    pub(crate) fn write_mode_open(&self) -> bool {
        matches!(
            self.mode(),
            Mode::Confirm(..)
                | Mode::RefChoice
                | Mode::Edit
                | Mode::EditCommitField
                | Mode::EditCommitMessage
                | Mode::Squash
                | Mode::SquashMessage
                | Mode::Move
        )
    }

    /// A view with a diff pane is on screen (and no popup over it): the
    /// keys and the wheel that change how a diff is shown act.
    pub(crate) fn diff_on_screen(&self) -> bool {
        match self.mode() {
            Mode::Normal | Mode::Squash | Mode::Move => self.show_commit_diff,
            Mode::Staging | Mode::Stash | Mode::UndoList | Mode::Reflog | Mode::Compare => true,
            Mode::Refs => self.refs.as_ref().is_some_and(|refs| !refs.side.hidden),
            Mode::Repos => self.repos.as_ref().is_some_and(|view| !view.side.side.hidden),
            _ => false,
        }
    }

    /// Columns one key press or wheel step moves a diff sideways.
    pub(crate) const DIFF_SIDEWAYS_STEP: usize = 8;

    /// Moves the diff on screen sideways by `columns` (negative: left).
    /// The drawing stops it at the longest line shown. With wrapped
    /// lines there is nothing to move, and that is said.
    pub(crate) fn shift_diff(&mut self, columns: isize) {
        if self.settings.resolved.diff_wrap == Some(true) {
            self.status_message =
                Some("Long lines are wrapped: nothing to scroll sideways. ~ turns wrapping off.".into());
            return;
        }
        let before = self.diff_look.shift;
        self.diff_look.shift = before.saturating_add_signed(columns);
        // A selection is cells of the screen: the text under it moved.
        if self.diff_look.shift != before {
            self.clear_text_selection();
        }
    }

    /// `~` wraps long lines of a diff or cuts them, `#` shows line
    /// numbers; `Shift+←` / `Shift+→` (or `(` / `)`) move a cut diff
    /// sideways, `Shift+Home` / `Shift+End` (or `^` / `$`) to its start /
    /// end. `true`: the key was one of these and a diff is on screen.
    fn handle_diff_look_key(&mut self, key: KeyEvent) -> bool {
        if !self.diff_on_screen()
            || key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return false;
        }
        let step = Self::DIFF_SIDEWAYS_STEP as isize;
        let shifted = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Char(toggle @ ('~' | '#')) => {
                let key = if toggle == '~' { "diff_wrap" } else { "diff_line_numbers" };
                self.flip_option(key);
            }
            KeyCode::Left if shifted => self.shift_diff(-step),
            KeyCode::Right if shifted => self.shift_diff(step),
            KeyCode::Char('(') => self.shift_diff(-step),
            KeyCode::Char(')') => self.shift_diff(step),
            KeyCode::Home if shifted => self.shift_diff(isize::MIN),
            KeyCode::End if shifted => self.shift_diff(isize::MAX),
            // In the branches views `^` sets what a branch tracks.
            KeyCode::Char('^') if !matches!(self.mode(), Mode::Refs) => self.shift_diff(isize::MIN),
            KeyCode::Char('$') => self.shift_diff(isize::MAX),
            _ => return false,
        }
        true
    }

    /// Routes one key: first the overlays (context menu, About, help), then
    /// the keys that work everywhere (help, Esc on a text selection, Ctrl+L,
    /// Ctrl+V, Ctrl+C on a selection, Ctrl+Shift+J), then the handler of the current
    /// mode. The order matters: an open overlay swallows every key.
    ///
    /// Returns `true` if the app should quit.
    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        // The shell of `!` is shown: every key is its own, none reaches
        // the screen behind, and `q` does not quit.
        if self.shell_has_input() {
            return self.handle_shell_key(key);
        }
        // The `.` menu: every key is the menu's, none reaches the screen
        // behind, and `q` does not quit.
        if self.context_menu.is_some() {
            match key.code {
                KeyCode::Esc | KeyCode::Tab | KeyCode::BackTab => {
                    self.context_menu = None;
                }
                // The list keys of every list. Up and Down go around the
                // ends; the page keys and Home / End stop at them.
                KeyCode::Up | KeyCode::Char('k') => {
                    if let Some(menu) = self.context_menu.as_mut() {
                        menu.selected = menu
                            .selected
                            .checked_sub(1)
                            .unwrap_or(menu.actions.len() - 1);
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if let Some(menu) = self.context_menu.as_mut() {
                        menu.selected = (menu.selected + 1) % menu.actions.len();
                    }
                }
                KeyCode::Home
                | KeyCode::End
                | KeyCode::PageUp
                | KeyCode::PageDown
                | KeyCode::Char('g' | 'G' | 'p' | 'P') => {
                    const PAGE: usize = 5;
                    if let Some(menu) = self.context_menu.as_mut() {
                        let last = menu.actions.len().saturating_sub(1);
                        menu.selected = match key.code {
                            KeyCode::Home | KeyCode::Char('g') => 0,
                            KeyCode::End | KeyCode::Char('G') => last,
                            KeyCode::PageUp | KeyCode::Char('P') => {
                                menu.selected.saturating_sub(PAGE)
                            }
                            _ => (menu.selected + PAGE).min(last),
                        };
                    }
                }
                // A digit runs the item with that number at once; a number
                // no item has leaves the menu as it is.
                KeyCode::Char(shortcut @ '0'..='9') => {
                    let action_index = self.context_menu.as_ref().and_then(|menu| {
                        menu.action_index_for_shortcut(shortcut.to_digit(10)? as usize)
                    });
                    if let Some(action_index) = action_index {
                        if let Some(menu) = self.context_menu.as_mut() {
                            menu.selected = action_index;
                        }
                        self.execute_context_menu_action();
                    }
                }
                KeyCode::Enter => {
                    self.execute_context_menu_action();
                }
                _ => {}
            }
            return false;
        }
        // About: any key closes it, and is not a key of the screen behind.
        if self.show_about {
            self.show_about = false;
            return false;
        }
        // "Repository switched": Enter and Esc close it, every other key
        // is swallowed; none is a key of the screen behind.
        if self.switched_notice.is_some() {
            if matches!(key.code, KeyCode::Enter | KeyCode::Esc) {
                self.switched_notice = None;
            }
            return false;
        }
        // Help: its close keys close it, the list keys scroll it, `/`
        // searches it, any other key is swallowed.
        if self.show_help {
            if self.handle_help_search(key) {
                return false;
            }
            match key.code {
                KeyCode::Char('h')
                | KeyCode::Char('?')
                | KeyCode::F(1)
                | KeyCode::Char('q')
                | KeyCode::Enter
                | KeyCode::Esc
                | KeyCode::Tab
                | KeyCode::BackTab => {
                    self.close_help();
                }
                // Text longer than the popup: the list keys scroll it.
                KeyCode::Down | KeyCode::Char('j') => self.scroll_help(1, 0),
                KeyCode::Up | KeyCode::Char('k') => self.scroll_help(-1, 0),
                KeyCode::PageDown | KeyCode::Char('p') => self.scroll_help(0, 1),
                KeyCode::PageUp | KeyCode::Char('P') => self.scroll_help(0, -1),
                KeyCode::End | KeyCode::Char('G') => self.scroll_help(isize::MAX, 0),
                KeyCode::Home | KeyCode::Char('g') => self.scroll_help(isize::MIN, 0),
                _ => {}
            }
            return false;
        }
        // The `:` bar: every key is text there or ends the typing. One
        // left behind by the mouse (another view, another pane) is gone.
        if self.diff_look.go.is_some() {
            if self.go_typing() {
                return self.handle_go_input(key);
            }
            self.diff_look.go = None;
        }
        // The find bar of the diff: every key is text there or ends the
        // typing, `h`, `?` and `q` included.
        if self.diff_find_typing() {
            return self.handle_diff_find_input(key);
        }
        // The find bar of a files pane, the same way.
        if self.file_find_typing() {
            return self.handle_file_find_input(key);
        }
        // The message editors: letters are text there, so help is on F1,
        // and on ? in view mode, where ? is no text (h is cursor left).
        if let Some(insert) = self.message_editor_insert_mode()
            && (key.code == KeyCode::F(1) || (key.code == KeyCode::Char('?') && !insert))
        {
            self.open_help();
            return false;
        }
        // Everywhere else h and ? open the help, unless they are text there.
        if matches!(key.code, KeyCode::Char('h') | KeyCode::Char('?')) && self.can_open_help() {
            self.open_help();
            return false;
        }
        // Esc drops what is selected with the mouse before it does anything
        // else on the screen.
        if key.code == KeyCode::Esc && self.text_selection.is_some() {
            self.clear_text_selection();
            return false;
        }
        // Ctrl+L: repaint the whole screen.
        if key.code == KeyCode::Char('l') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.force_redraw = true;
            return false;
        }
        // Ctrl+V pastes where text is typed and does nothing elsewhere: it
        // must not reach the mode as a plain `v` (show / hide a pane).
        if key.code == KeyCode::Char('v') && key.modifiers.contains(KeyModifiers::CONTROL) {
            if self.can_paste_here() {
                self.paste_from_clipboard();
            }
            return false;
        }
        // Ctrl+C copies when text is selected; without a selection it goes
        // on to the mode (where it usually quits).
        if key.code == KeyCode::Char('c')
            && key.modifiers.contains(KeyModifiers::CONTROL)
            && self
                .text_selection
                .as_ref()
                .is_some_and(|selection| !selection.text.trim().is_empty())
        {
            self.copy_selected_text();
            return false;
        }
        // A selection that does not follow what the key may scroll or
        // change. The menu keeps it: it has "Copy selection".
        if self.selection_is_cells_only() && key.code != KeyCode::Char('.') {
            self.clear_text_selection();
        }
        // Ctrl+J / Ctrl+Shift+J toggles the debugger overlay, except while a
        // text field is being typed into (e.g. "README.md" in search).
        let typing = matches!(
            self.mode(),
            Mode::Search
                | Mode::Edit
                | Mode::SquashMessage
                | Mode::EditCommitMessage
                | Mode::EditCommitField
                | Mode::RefChoice
        ) || self.refs_filter_input()
            || self.options_typing()
            || self.repos_typing()
            || self.reflog_typing()
            || self.compare_typing();
        if is_debugger_key(key) && !typing {
            self.toggle_debugger();
            return false;
        }
        // `!` in every view: the shell.
        if !typing && !self.popup_visible() && key.code == KeyCode::Char('!') {
            self.open_shell();
            return false;
        }
        // `:` in the commit list and in every diff pane: the go bar.
        if !typing && key.code == KeyCode::Char(':') && self.open_go() {
            return false;
        }
        // How the diff on screen is shown: the same keys in every view
        // that has one.
        if !typing
            && (self.handle_diff_look_key(key) || self.handle_diff_find_key(key) || self.handle_file_find_key(key))
        {
            return false;
        }
        // A staging job writes the index: what changes the repository
        // goes through one of these popups and editors, and they take
        // only Esc until the job is done. (An action that slips by is
        // refused by git itself: the job holds `index.lock`.)
        if key.code != KeyCode::Esc && self.write_mode_open() && self.index_busy() {
            return false;
        }
        match self.mode() {
            Mode::Normal => self.handle_normal(key),
            Mode::Search => self.handle_search(key),
            Mode::Edit => self.handle_edit(key),
            Mode::Staging => self.handle_staging(key),
            Mode::Stash => self.handle_stash(key),
            Mode::Refs => self.handle_refs(key),
            Mode::RefChoice => self.handle_ref_choice(key),
            Mode::UndoList => self.handle_undo_list(key),
            Mode::Options => self.handle_options(key),
            Mode::Repos => self.handle_repos(key),
            Mode::Reflog => self.handle_reflog(key),
            Mode::Compare => self.handle_compare(key),
            Mode::Squash => self.handle_squash(key),
            Mode::Move => self.handle_move(key),
            Mode::SquashMessage => self.handle_squash_message(key),
            Mode::EditCommitMessage => self.handle_commit_message_editor(key),
            Mode::EditCommitField => self.handle_commit_field_editor(key),
            Mode::Debugger => self.handle_debugger(key),
            Mode::Confirm(..) => self.handle_confirm(key),
        }
    }

    // ── App impl: commit list keys ───────────────────────────────────────

    /// Keys of the commit list (`Mode::Normal`), including its panes: the
    /// move keys go to the pane that has the focus. Returns `true` to quit.
    pub(crate) fn handle_normal(&mut self, key: KeyEvent) -> bool {
        let page_size = self.commit_list_page_size();
        let (diff_info_page_size, diff_page_size) = self.commit_diff_page_steps();
        // The Details pane takes focus only for the "Uncommitted changes"
        // row; once another row is selected the list has it again.
        if self.commit_list_focus == CommitListFocus::Details && !self.working_tree_selected() {
            self.commit_list_focus = CommitListFocus::List;
        }
        if self.commit_list_focus == CommitListFocus::Files && !self.show_commit_diff {
            self.commit_list_focus = CommitListFocus::List;
        }
        let files_page = self
            .commit_files_region()
            .map_or(1, crate::app::layout::pane_page_step) as isize;
        let panes_to_cycle = self.show_commit_diff || self.working_tree_selected();
        let details_page = self
            .commit_details_region()
            .map_or(1, crate::app::layout::pane_page_step) as isize;
        // The keys every numbered view shares (view switch, fetch, pull,
        // undo) come first.
        if self.handle_view_key(key) || self.handle_line_mark_key(key) {
            return false;
        }
        match key.code {
            KeyCode::Char('q') => return true,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return true,
            // Esc goes back to the list from any pane; it closes none of
            // them (v shows and hides the diff pane).
            KeyCode::Esc if self.commit_list_focus != CommitListFocus::List => {
                self.commit_list_focus = CommitListFocus::List;
            }
            // A file search git is still working on: Esc stops it first.
            KeyCode::Esc if self.stop_file_search() => {}
            // A search that is kept: Esc drops it first, as in the files
            // and the diff pane; the next one is the list's own.
            KeyCode::Esc if self.search_kept() => self.clear_search_results(),
            // On the list, inside a merge: one level out, like Backspace.
            KeyCode::Esc if !self.drill_stack.is_empty() => {
                self.mark_perf_action("commit_list.action.drill_back");
                self.drill_back()
            }
            // Nothing else to leave: the mark of a comparison.
            KeyCode::Esc if self.compare_mark.is_some() => self.forget_compare_mark(),
            KeyCode::BackTab if panes_to_cycle => self.cycle_commit_diff_focus(false),
            // Some terminals send Tab with Shift held instead of BackTab.
            KeyCode::Tab if panes_to_cycle && key.modifiers.contains(KeyModifiers::SHIFT) => {
                self.cycle_commit_diff_focus(false);
            }
            KeyCode::Tab if panes_to_cycle => self.cycle_commit_diff_focus(true),
            KeyCode::Down | KeyCode::Char('j') => match self.commit_list_focus {
                CommitListFocus::List => {
                    self.move_down();
                    self.mark_perf_action("commit_list.action.move_down");
                    self.commit_diff_scroll = 0;
                    self.commit_diff_info_scroll = 0;
                    self.schedule_selected_stats_load();
                }
                CommitListFocus::DiffInfo => {
                    self.mark_perf_action("commit_list.action.diff_info_scroll_down");
                    let previous = self.commit_diff_info_scroll;
                    self.commit_diff_info_scroll = self.commit_diff_info_scroll.saturating_add(1);
                    if let Some((info, _)) = self.commit_diff_regions() {
                        self.preserve_text_selection_on_scroll(
                            info,
                            true,
                            self.commit_diff_info_scroll.abs_diff(previous),
                        );
                    }
                }
                CommitListFocus::Diff => {
                    self.mark_perf_action("commit_list.action.diff_scroll_down");
                    let previous = self.commit_diff_scroll;
                    self.commit_diff_scroll = self.commit_diff_scroll.saturating_add(1);
                    if let Some((_, diff)) = self.commit_diff_regions() {
                        self.preserve_text_selection_on_scroll(
                            diff,
                            true,
                            self.commit_diff_scroll.abs_diff(previous),
                        );
                    }
                }
                CommitListFocus::Files => self.move_files_row(1),
                CommitListFocus::Details => self.scroll_working_tree_details(1),
            },
            KeyCode::Up | KeyCode::Char('k') => match self.commit_list_focus {
                CommitListFocus::List => {
                    self.move_up();
                    self.mark_perf_action("commit_list.action.move_up");
                    self.commit_diff_scroll = 0;
                    self.commit_diff_info_scroll = 0;
                    self.schedule_selected_stats_load();
                }
                CommitListFocus::DiffInfo => {
                    self.mark_perf_action("commit_list.action.diff_info_scroll_up");
                    let previous = self.commit_diff_info_scroll;
                    self.commit_diff_info_scroll = self.commit_diff_info_scroll.saturating_sub(1);
                    if let Some((info, _)) = self.commit_diff_regions() {
                        self.preserve_text_selection_on_scroll(
                            info,
                            false,
                            previous.abs_diff(self.commit_diff_info_scroll),
                        );
                    }
                }
                CommitListFocus::Diff => {
                    self.mark_perf_action("commit_list.action.diff_scroll_up");
                    let previous = self.commit_diff_scroll;
                    self.commit_diff_scroll = self.commit_diff_scroll.saturating_sub(1);
                    if let Some((_, diff)) = self.commit_diff_regions() {
                        self.preserve_text_selection_on_scroll(
                            diff,
                            false,
                            previous.abs_diff(self.commit_diff_scroll),
                        );
                    }
                }
                CommitListFocus::Files => self.move_files_row(-1),
                CommitListFocus::Details => self.scroll_working_tree_details(-1),
            },
            KeyCode::Char('g') | KeyCode::Home => match self.commit_list_focus {
                CommitListFocus::List => {
                    self.move_top();
                    self.mark_perf_action("commit_list.action.move_top");
                    self.commit_diff_scroll = 0;
                    self.commit_diff_info_scroll = 0;
                    self.schedule_selected_stats_load();
                }
                CommitListFocus::DiffInfo => {
                    self.mark_perf_action("commit_list.action.diff_info_scroll_top");
                    self.commit_diff_info_scroll = 0;
                }
                CommitListFocus::Diff => {
                    self.mark_perf_action("commit_list.action.diff_scroll_top");
                    self.commit_diff_scroll = 0
                }
                CommitListFocus::Files => self.move_files_row(isize::MIN),
                CommitListFocus::Details => self.working_tree.details_scroll = 0,
            },
            KeyCode::Char('G') | KeyCode::End => {
                // The info and the patch pane: far past the end, the
                // drawing stops the scroll at the last line.
                if self.commit_list_focus == CommitListFocus::DiffInfo {
                    self.commit_diff_info_scroll = usize::MAX;
                }
                if self.commit_list_focus == CommitListFocus::Diff {
                    self.commit_diff_scroll = usize::MAX;
                }
                if self.commit_list_focus == CommitListFocus::Details {
                    self.scroll_working_tree_details(isize::MAX);
                }
                if self.commit_list_focus == CommitListFocus::Files {
                    self.move_files_row(isize::MAX);
                }
                if self.commit_list_focus == CommitListFocus::List {
                    // The last row is known only once all history is read.
                    if self.full_history_required("jumping to bottom") {
                        return false;
                    }
                    self.move_bottom();
                    self.mark_perf_action("commit_list.action.move_bottom");
                    self.commit_diff_scroll = 0;
                    self.commit_diff_info_scroll = 0;
                    self.schedule_selected_stats_load();
                }
            }
            KeyCode::Char('E') if self.commit_list_focus == CommitListFocus::List => {
                if self.full_history_required("moving commits") {
                    return false;
                }
                self.mark_perf_action("commit_list.action.enter_move");
                self.enter_move();
            }
            // `m`: to the merge that brought the selected commit in.
            KeyCode::Char('m') if self.commit_list_focus == CommitListFocus::List => {
                self.jump_to_merge_point();
                self.mark_perf_action("commit_list.action.jump_merge_point");
            }
            // `M`: back from `m`. (It was `b`, and `M` the merge view: that
            // is `\` now, so `b` and `t` could make a branch and a tag; those are `B` and `T` now.)
            KeyCode::Char('|') => self.compare_key(),
            KeyCode::Char('M') if self.commit_list_focus == CommitListFocus::List => {
                self.jump_back();
                self.mark_perf_action("commit_list.action.jump_back_from_merge_point");
            }
            // A branch / a tag at the selected commit, as in the `.` menu.
            KeyCode::Char(kind @ ('B' | 'T'))
                if self.commit_list_focus == CommitListFocus::List
                    && !key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                self.mark_perf_action("commit_list.action.new_ref_here");
                self.ask_new_ref_at_selected_commit(kind == 'T');
            }
            // `}` / `{`: the next / previous commit with a branch or tag.
            KeyCode::Char(c @ ('{' | '}')) if self.commit_list_focus == CommitListFocus::List => {
                self.jump_labeled(c == '}');
                self.mark_perf_action("commit_list.action.jump_labeled");
            }
            // `[`: the first parent. `]`: the nearest child.
            KeyCode::Char(c @ ('[' | ']')) if self.commit_list_focus == CommitListFocus::List => {
                self.jump_parent_or_child(c == '[');
                self.mark_perf_action("commit_list.action.jump_parent_child");
            }
            // Halfway jumps (gitk has nothing like it; borrowed from guitar):
            // binary-search seeking through six-figure histories in ~20 keys.
            KeyCode::Char('d' | 'u')
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && key.modifiers.contains(KeyModifiers::ALT)
                    && self.commit_list_focus == CommitListFocus::List =>
            {
                self.move_halfway(key.code == KeyCode::Char('d'));
                self.mark_perf_action("commit_list.action.move_halfway");
                self.commit_diff_scroll = 0;
                self.commit_diff_info_scroll = 0;
                self.schedule_selected_stats_load();
            }
            // p / P page like PgDn / PgUp, for keyboards without those keys.
            KeyCode::PageDown | KeyCode::Char('p') => match self.commit_list_focus {
                CommitListFocus::List => {
                    self.move_page_down(page_size);
                    self.mark_perf_action("commit_list.action.page_down");
                    self.commit_diff_scroll = 0;
                    self.commit_diff_info_scroll = 0;
                    self.schedule_selected_stats_load();
                }
                CommitListFocus::DiffInfo if self.show_commit_diff => {
                    self.mark_perf_action("commit_list.action.diff_info_page_down");
                    let previous = self.commit_diff_info_scroll;
                    self.commit_diff_info_scroll = self
                        .commit_diff_info_scroll
                        .saturating_add(diff_info_page_size);
                    if let Some((info, _)) = self.commit_diff_regions() {
                        self.preserve_text_selection_on_scroll(
                            info,
                            true,
                            self.commit_diff_info_scroll.abs_diff(previous),
                        );
                    }
                }
                CommitListFocus::Diff if self.show_commit_diff => {
                    self.mark_perf_action("commit_list.action.diff_page_down");
                    let previous = self.commit_diff_scroll;
                    self.commit_diff_scroll =
                        self.commit_diff_scroll.saturating_add(diff_page_size);
                    if let Some((_, diff)) = self.commit_diff_regions() {
                        self.preserve_text_selection_on_scroll(
                            diff,
                            true,
                            self.commit_diff_scroll.abs_diff(previous),
                        );
                    }
                }
                CommitListFocus::DiffInfo => {}
                CommitListFocus::Diff => {}
                CommitListFocus::Files => self.move_files_row(files_page),
                CommitListFocus::Details => self.scroll_working_tree_details(details_page),
            },
            KeyCode::PageUp | KeyCode::Char('P') => match self.commit_list_focus {
                CommitListFocus::List => {
                    self.move_page_up(page_size);
                    self.mark_perf_action("commit_list.action.page_up");
                    self.commit_diff_scroll = 0;
                    self.commit_diff_info_scroll = 0;
                    self.schedule_selected_stats_load();
                }
                CommitListFocus::DiffInfo if self.show_commit_diff => {
                    self.mark_perf_action("commit_list.action.diff_info_page_up");
                    let previous = self.commit_diff_info_scroll;
                    self.commit_diff_info_scroll = self
                        .commit_diff_info_scroll
                        .saturating_sub(diff_info_page_size);
                    if let Some((info, _)) = self.commit_diff_regions() {
                        self.preserve_text_selection_on_scroll(
                            info,
                            false,
                            previous.abs_diff(self.commit_diff_info_scroll),
                        );
                    }
                }
                CommitListFocus::Diff if self.show_commit_diff => {
                    self.mark_perf_action("commit_list.action.diff_page_up");
                    let previous = self.commit_diff_scroll;
                    self.commit_diff_scroll =
                        self.commit_diff_scroll.saturating_sub(diff_page_size);
                    if let Some((_, diff)) = self.commit_diff_regions() {
                        self.preserve_text_selection_on_scroll(
                            diff,
                            false,
                            previous.abs_diff(self.commit_diff_scroll),
                        );
                    }
                }
                CommitListFocus::DiffInfo => {}
                CommitListFocus::Diff => {}
                CommitListFocus::Files => self.move_files_row(-files_page),
                CommitListFocus::Details => self.scroll_working_tree_details(-details_page),
            },
            KeyCode::Char('e') => {
                if self.full_history_required("editing commits") {
                    return false;
                }
                self.mark_perf_action("commit_list.action.enter_edit");
                self.enter_edit()
            }
            KeyCode::Char('v') => {
                self.mark_perf_action("commit_list.action.toggle_diff");
                self.toggle_commit_diff()
            }
            KeyCode::Char('.') => {
                self.mark_perf_action("commit_list.action.open_context_menu");
                self.open_context_menu_for_active_pane()
            }
            // The row of the uncommitted changes: its untracked folders
            // as one entry each, or every file, as in staging.
            KeyCode::Char('\\') if self.working_tree_selected() => self.toggle_untracked_folders(),
            KeyCode::Char('l') => {
                self.mark_perf_action("commit_list.action.cycle_commit_list_view");
                self.cycle_commit_list_view()
            }
            KeyCode::Char('L') => {
                self.mark_perf_action("commit_list.action.cycle_commit_list_view_back");
                self.cycle_commit_list_view_back()
            }
            // `\` and Shift+Enter: the merge view of the merge that brought
            // the selected commit in.
            KeyCode::Char('\\') => {
                self.mark_perf_action("commit_list.action.drill_into_merge_of_selected");
                self.drill_into_merge_of_selected()
            }
            KeyCode::Enter if key.modifiers.contains(KeyModifiers::SHIFT) => {
                self.mark_perf_action("commit_list.action.drill_into_merge_of_selected");
                self.drill_into_merge_of_selected()
            }
            // On the "Uncommitted changes" row Enter opens staging, like `s`.
            KeyCode::Enter if self.working_tree_selected() => {
                self.commit_list_focus = CommitListFocus::List;
                self.mark_perf_action("commit_list.action.enter_staging");
                self.enter_staging()
            }
            // Enter on a merge (or on a "… hidden" row): its merge view.
            KeyCode::Enter => {
                self.mark_perf_action("commit_list.action.drill_into_selected");
                self.drill_into_selected()
            }
            KeyCode::Backspace => {
                self.mark_perf_action("commit_list.action.drill_back");
                self.drill_back()
            }
            KeyCode::Char('O') => {
                self.mark_perf_action("commit_list.action.toggle_commit_sort");
                self.toggle_commit_sort()
            }
            KeyCode::Char('/') => self.open_search(),
            // Shift reverses the match-hop direction: N = previous.
            KeyCode::Char('n') => self.move_search_match(true),
            KeyCode::Char('N') => self.move_search_match(false),
            // w is push, as in the branches view: here the current branch
            // up to the selected commit.
            KeyCode::Char('w') => self.ask_push_up_to_selected(),
            // W stashes the uncommitted changes, as in staging.
            KeyCode::Char('W') => self.request_stash(false),
            // R reverts the selected commit: a new commit on top, asked first.
            KeyCode::Char('R') => self.ask_revert(),
            // A puts what is staged into the selected commit, asked first.
            KeyCode::Char('A') => self.ask_put_into(),
            // D deletes the selected commit from the branch, asked first.
            KeyCode::Char('D') if self.commit_list_focus == CommitListFocus::List => {
                self.ask_delete_commit()
            }
            // z "zooms" the list to the search matches, Z drops the search.
            KeyCode::Char('z') => self.toggle_search_filter(),
            KeyCode::Char('Z') => self.clear_search_results(),
            KeyCode::Char('r') | KeyCode::F(5) => {
                self.mark_perf_action("commit_list.action.reload");
                self.reload_repo()
            }
            KeyCode::Char('C') => {
                if self.full_history_required("starting squash") {
                    return false;
                }
                self.mark_perf_action("commit_list.action.enter_squash");
                self.enter_squash()
            }
            KeyCode::Char(' ') => {
                if self.full_history_required("collapsing branches") {
                    return false;
                }
                self.mark_perf_action("commit_list.action.toggle_collapse");
                self.toggle_collapse()
            }
            _ => {}
        }
        false
    }

    // ── App impl: confirm popup keys ─────────────────────────────────────

    /// Keys inside the confirmation popup. Cancelling simply pops the popup
    /// off the navigation stack, which lands back on whichever screen opened
    /// it — no per-action restore table needed.
    pub(crate) fn handle_confirm(&mut self, key: KeyEvent) -> bool {
        // Left / Right / Tab move the highlight between Yes and No.
        if matches!(
            key.code,
            KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::BackTab
        ) {
            if let Mode::Confirm(_, yes) = self.nav.mode_mut() {
                *yes = !*yes;
            }
            return false;
        }

        // Conflict popup: Esc must not abort the rebase — it only hides the
        // popup so the user can go fix things (E reopens it).
        if key.code == KeyCode::Esc
            && matches!(
                self.mode(),
                Mode::Confirm(ConfirmAction::MoveConflict { .. }, _)
            )
        {
            self.nav.pop();
            return false;
        }

        // y / n answer directly, Enter takes the highlighted answer; any
        // other key leaves the question open.
        let confirmed = match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => true,
            // q on "Quit ghh?" is a yes: q q quits.
            KeyCode::Char('q') if matches!(self.mode(), Mode::Confirm(ConfirmAction::Quit, _)) => {
                true
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => false,
            KeyCode::Enter => match self.mode() {
                Mode::Confirm(_, yes) => *yes,
                _ => false,
            },
            _ => return false,
        };

        // Close the popup; the opener's mode becomes active again.
        let Some(Mode::Confirm(action, _)) = self.nav.pop() else {
            return false;
        };

        if confirmed {
            match action {
                ConfirmAction::RemoveOrSegment {
                    field_index,
                    segment_index,
                    ..
                } => self.remove_or_segment_confirmed(field_index, segment_index),
                ConfirmAction::SaveEdit => self.execute_save_edit(),
                ConfirmAction::SaveEditFromMessageEditor => {
                    self.save_commit_field_editor_confirmed();
                }
                ConfirmAction::DiscardEditMessageEditor => self.discard_commit_field_editor(),
                ConfirmAction::DiscardStagingMessageEditor => self.discard_commit_message_editor(),
                ConfirmAction::DiscardSquashMessageEditor => self.discard_squash_message_editor(),
                ConfirmAction::Commit { msg } => return self.execute_commit(msg),
                ConfirmAction::Quit => return true,
                ConfirmAction::EndShell { .. } => self.end_shell(),
                ConfirmAction::RestoreOptions { .. } => self.restore_default_options(),
                ConfirmAction::AdvancedGitUser => self.set_advanced_git_user(),
                ConfirmAction::Squash {
                    base_hash,
                    squash_hashes,
                    message,
                } => self.execute_squash_with_message(base_hash, squash_hashes, message),
                ConfirmAction::Move {
                    lowest_hash, todo, ..
                } => self.execute_move(lowest_hash, todo),
                ConfirmAction::MoveConflict { .. } => self.resolve_move_conflict(true),
                ConfirmAction::StashPop { entry } => self.execute_stash_apply(entry, true),
                ConfirmAction::StashDrop { entry } => self.execute_stash_drop(entry),
                ConfirmAction::RefOp { op, .. } => self.execute_ref_op(op),
            }
        } else if matches!(action, ConfirmAction::MoveConflict { .. }) {
            // "No" on a conflict is an answer too, not a plain cancel.
            self.resolve_move_conflict(false);
        } else if matches!(action, ConfirmAction::Squash { .. }) {
            // Back in the squash picker: put the cursor on the base commit.
            if let Some(sq) = &self.squash {
                let base_idx = sq.base_idx;
                self.select_commit_idx(base_idx);
            }
        }
        false
    }

    // ── App impl: debugger keys ──────────────────────────────────────────

    /// Rows one page key scrolls the debugger log by; 10 when the screen
    /// size is not known yet, never less than 1.
    fn debugger_page_rows() -> usize {
        Self::screen_area().map_or(10, |area| usize::from(area.height.saturating_sub(5)).max(1))
    }

    /// Keys of the debugger overlay: scroll the event log, `c` clears it,
    /// Esc / Backspace close it (and the key that opened it, taken in
    /// `handle_key`). Returns `true` to quit.
    pub(crate) fn handle_debugger(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Char('q') => return true,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return true,
            KeyCode::Esc | KeyCode::Backspace => self.toggle_debugger(),
            KeyCode::Down | KeyCode::Char('j') => self.event_bus.scroll_down(),
            KeyCode::Up | KeyCode::Char('k') => self.event_bus.scroll_up(),
            // A page is the rows the list shows (title, hint, two borders
            // off the screen height), less one so a line carries over.
            KeyCode::PageUp | KeyCode::Char('P') => {
                self.event_bus.scroll_page(Self::debugger_page_rows(), true)
            }
            KeyCode::PageDown | KeyCode::Char('p') => {
                self.event_bus.scroll_page(Self::debugger_page_rows(), false)
            }
            KeyCode::Char('g') | KeyCode::Home => self.event_bus.scroll_to_start(),
            KeyCode::Char('G') | KeyCode::End => self.event_bus.jump_to_end(),
            KeyCode::Char('c') => self.event_bus.clear(),
            KeyCode::Char('y') => {
                let text = crate::ui::screens::debugger::log_text(self);
                match text.is_empty() {
                    true => self.status_message = Some("No events to copy.".into()),
                    false => self.copy_text(&text, "the events"),
                }
            }
            KeyCode::Char('.') => self.open_debugger_menu(1, 2),
            _ => {}
        }
        false
    }

    /// The menu of the debugger at cell (`x`, `y`): its keys.
    pub(crate) fn open_debugger_menu(&mut self, x: u16, y: u16) {
        use crate::app::models::ContextMenuAction as Entry;
        self.open_context_menu(
            x,
            y,
            vec![
                Entry::key("Copy the events  y", KeyCode::Char('y'), "copy"),
                Entry::danger_key("Clear the events  c", KeyCode::Char('c'), "clears"),
            ],
        );
    }
}

// ── Tests: debugger keys ─────────────────────────────────────────────────

#[cfg(test)]
mod debugger_tests {
    use crate::app::App;
    use crate::app::features::commit_list::testing::{
        app_with, linear, press, press_all, set_screen,
    };
    use crate::app::models::Mode;
    use crate::events::models::{AppEvent, ScreenId, TraceLevel};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    /// The debugger is the mode on top.
    fn debugger_open(app: &App) -> bool {
        matches!(app.mode(), Mode::Debugger)
    }

    /// Ctrl+Shift+J (Ctrl+J where the terminal drops the Shift) opens the
    /// debugger over the commit list and closes it again; `D` does not.
    #[test]
    fn ctrl_shift_j_opens_and_closes_the_debugger() {
        let mut app = app_with(linear(3), "dbg-toggle");
        assert!(!app.process_key(crate::app::input::dispatch::DEBUGGER_KEY));
        assert!(debugger_open(&app));
        assert_eq!(app.current_screen(), ScreenId::Debugger);
        app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);
        assert!(matches!(app.mode(), Mode::Normal));
    }

    /// A terminal with the kitty protocol sends the Shift too; plain
    /// `j`, `d` and `D` (the old key) are not the key.
    #[test]
    fn only_ctrl_j_with_or_without_shift_opens_the_debugger() {
        let mut app = app_with(linear(3), "dbg-lower");
        for code in ['j', 'd', 'D'] {
            press(&mut app, KeyCode::Char(code));
            press(&mut app, KeyCode::Esc);
            assert!(matches!(app.mode(), Mode::Normal), "{code}");
        }
        app.process_key(KeyEvent::new(
            KeyCode::Char('J'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ));
        assert!(debugger_open(&app));
    }

    /// Esc and Backspace close the debugger and do not quit.
    #[test]
    fn esc_and_backspace_close_the_debugger() {
        for close in [KeyCode::Esc, KeyCode::Backspace] {
            let mut app = app_with(linear(3), "dbg-close");
            app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);
            assert!(!press(&mut app, close), "{close:?} does not quit");
            assert!(matches!(app.mode(), Mode::Normal), "{close:?}");
        }
    }

    /// The debugger lies over the mode it was opened from and gives it back
    /// untouched: the squash picker with its marks, the move preview.
    #[test]
    fn closing_returns_to_the_mode_it_was_opened_from() {
        let mut app = app_with(linear(4), "dbg-over-squash");
        app.list_state.select(Some(0));
        press_all(
            &mut app,
            &[KeyCode::Char('C'), KeyCode::Down, KeyCode::Char(' ')],
        );
        assert!(matches!(app.mode(), Mode::Squash));
        app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);
        assert!(debugger_open(&app));
        app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);
        assert!(matches!(app.mode(), Mode::Squash));
        assert!(app.squash.as_ref().unwrap().squash_set.contains(&1));

        let mut app = app_with(linear(4), "dbg-over-move");
        app.move_state = Some(crate::app::models::MoveState {
            chain: vec![0, 1, 2, 3],
            from: 0,
            pos: 1,
        });
        app.nav.push(Mode::Move);
        app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);
        assert!(debugger_open(&app));
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Move));
        assert_eq!(app.move_state.as_ref().unwrap().pos, 1);
    }

    /// Over a question the debugger opens too, and the question is still
    /// there, unanswered, when it closes.
    #[test]
    fn debugger_opens_over_a_confirm_popup() {
        use crate::app::models::ConfirmAction;
        let mut app = app_with(linear(3), "dbg-over-confirm");
        app.nav.push(Mode::Confirm(ConfirmAction::Quit, false));
        app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);
        assert!(debugger_open(&app));
        app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);
        assert!(matches!(
            app.mode(),
            Mode::Confirm(ConfirmAction::Quit, false)
        ));
    }

    /// Where `D` is a letter of the text, it is typed, not taken.
    #[test]
    fn shift_d_is_text_where_text_is_typed() {
        // The search popup.
        let mut app = app_with(linear(3), "dbg-typing-search");
        press(&mut app, KeyCode::Char('/'));
        assert!(matches!(app.mode(), Mode::Search));
        press(&mut app, KeyCode::Char('D'));
        assert!(matches!(app.mode(), Mode::Search));
        assert_eq!(app.search.value(app.search.field), "D");
        // The debugger key opens nothing while text is typed.
        app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);
        assert!(matches!(app.mode(), Mode::Search));

        // The commit edit form, on a field that takes text.
        let mut app = app_with(linear(3), "dbg-typing-edit");
        app.list_state.select(Some(0));
        press_all(&mut app, &[KeyCode::Char('e'), KeyCode::Tab]);
        assert!(matches!(app.mode(), Mode::Edit));
        press(&mut app, KeyCode::Char('D'));
        assert!(matches!(app.mode(), Mode::Edit));
        assert_eq!(app.edit.as_ref().unwrap().author_name, "Author 0D");

        // The message editor opened from that form.
        press_all(&mut app, &[KeyCode::BackTab, KeyCode::Enter]);
        assert!(matches!(app.mode(), Mode::EditCommitField));
        press(&mut app, KeyCode::Char('D'));
        assert!(matches!(app.mode(), Mode::EditCommitField));
        let editor = app.commit_msg_editor.as_ref().unwrap();
        assert!(editor.lines.join("\n").contains('D'));

        // The squash message editor.
        let mut app = app_with(linear(3), "dbg-typing-squash");
        app.list_state.select(Some(0));
        press_all(
            &mut app,
            &[
                KeyCode::Char('C'),
                KeyCode::Down,
                KeyCode::Char(' '),
                KeyCode::Enter,
                KeyCode::Char('i'),
            ],
        );
        assert!(matches!(app.mode(), Mode::SquashMessage));
        press(&mut app, KeyCode::Char('D'));
        assert!(matches!(app.mode(), Mode::SquashMessage));
        let editor = &app.squash_msg.as_ref().unwrap().editor;
        assert!(editor.lines.join("\n").contains('D'));

        // The commit message editor of staging.
        let mut app = app_with(linear(3), "dbg-typing-commit");
        let mut editor = crate::app::editor::MultilineEditor::new("");
        editor.insert_mode = true;
        app.commit_msg_editor = Some(editor);
        app.nav.push(Mode::EditCommitMessage);
        press(&mut app, KeyCode::Char('D'));
        assert!(matches!(app.mode(), Mode::EditCommitMessage));
        assert_eq!(app.commit_msg_editor.as_ref().unwrap().lines, vec!["D"]);
    }

    /// The name of a new branch can have a `D` in it.
    #[test]
    fn shift_d_is_text_in_a_name_popup() {
        let mut app = app_with(linear(3), "dbg-typing-name");
        app.list_state.select(Some(0));
        press(&mut app, KeyCode::Char('B'));
        assert!(matches!(app.mode(), Mode::RefChoice));
        press(&mut app, KeyCode::Char('D'));
        assert!(matches!(app.mode(), Mode::RefChoice));
        let name = app.ref_choice.as_ref().unwrap().input.as_ref().unwrap();
        assert_eq!(name.1, "D");
    }

    /// Opening shows the newest events, wherever the log was left.
    #[test]
    fn opening_jumps_to_the_newest_event() {
        let mut app = app_with(linear(3), "dbg-open-newest");
        app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);
        press_all(&mut app, &[KeyCode::Char('k'), KeyCode::Char('k')]);
        assert_eq!(app.event_bus.scroll, 2);
        app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);
        app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);
        assert_eq!(app.event_bus.scroll, 0);
    }

    /// k / Up go one row towards older events, j / Down towards newer ones,
    /// and stop at the newest.
    #[test]
    fn line_keys_scroll_the_log_one_row() {
        let mut app = app_with(linear(3), "dbg-lines");
        app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);
        press(&mut app, KeyCode::Char('k'));
        press(&mut app, KeyCode::Up);
        assert_eq!(app.event_bus.scroll, 2, "k and Up: towards older");
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.event_bus.scroll, 1);
        press(&mut app, KeyCode::Down);
        assert_eq!(app.event_bus.scroll, 0, "j and Down: towards newer");
        press(&mut app, KeyCode::Down);
        assert_eq!(app.event_bus.scroll, 0, "stops at the newest");
    }

    /// A page is the rows of the log less one: the screen height less the
    /// title, the status line, the two borders and the row carried over.
    #[test]
    fn page_keys_scroll_by_the_rows_of_the_log() {
        let mut app = app_with(linear(3), "dbg-pages");
        set_screen(100, 25);
        app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);
        press(&mut app, KeyCode::PageUp);
        assert_eq!(app.event_bus.scroll, 20);
        press(&mut app, KeyCode::Char('P'));
        assert_eq!(app.event_bus.scroll, 40, "P pages like PgUp");
        press(&mut app, KeyCode::PageDown);
        assert_eq!(app.event_bus.scroll, 20);
        press(&mut app, KeyCode::Char('p'));
        assert_eq!(app.event_bus.scroll, 0, "p pages like PgDn");
        press(&mut app, KeyCode::PageDown);
        assert_eq!(app.event_bus.scroll, 0, "stops at the newest");

        // A screen too low for a log row still pages by one.
        set_screen(100, 4);
        press(&mut app, KeyCode::PageUp);
        assert_eq!(app.event_bus.scroll, 1);
    }

    /// g / Home scroll past every event (the drawing stops at the oldest);
    /// G / End go back to the newest.
    #[test]
    fn g_and_home_go_to_the_oldest_and_shift_g_and_end_to_the_newest() {
        for (oldest, newest) in [
            (KeyCode::Char('g'), KeyCode::Char('G')),
            (KeyCode::Home, KeyCode::End),
        ] {
            let mut app = app_with(linear(3), "dbg-ends");
            app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);
            press(&mut app, oldest);
            assert!(
                app.event_bus.scroll >= app.event_bus.events().len(),
                "{oldest:?}: beyond every event, the drawing stops at the oldest"
            );
            press(&mut app, newest);
            assert_eq!(app.event_bus.scroll, 0, "{newest:?}");
        }
    }

    /// `c` empties the log and resets its scroll; the debugger stays open.
    #[test]
    fn c_clears_the_log() {
        let mut app = app_with(linear(3), "dbg-clear");
        app.event_bus.trace_level(TraceLevel::Error, "kept until c");
        app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);
        press(&mut app, KeyCode::Char('k'));
        assert!(!app.event_bus.events().is_empty());
        press(&mut app, KeyCode::Char('c'));
        assert!(app.event_bus.events().is_empty());
        assert_eq!(app.event_bus.scroll, 0);
        assert!(debugger_open(&app), "clearing does not close");
    }

    /// q and Ctrl+C quit from the debugger; Ctrl+C is not taken for `c`.
    #[test]
    fn q_and_ctrl_c_quit_from_the_debugger() {
        let mut app = app_with(linear(3), "dbg-quit");
        app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);
        assert!(press(&mut app, KeyCode::Char('q')));
        let mut app = app_with(linear(3), "dbg-quit-ctrl-c");
        app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);
        assert!(app.process_key(KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL
        )));
        assert!(
            !app.event_bus.events().is_empty(),
            "Ctrl+C is not c: the log is not cleared"
        );
    }

    /// The keys of the screen behind do nothing while the debugger is open.
    #[test]
    fn keys_of_the_commit_list_do_not_reach_it() {
        let mut app = app_with(linear(5), "dbg-swallow");
        app.list_state.select(Some(2));
        app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);
        for code in [
            KeyCode::Char('v'),
            KeyCode::Char('e'),
            KeyCode::Char('C'),
            KeyCode::Char('/'),
            KeyCode::Char('l'),
            KeyCode::Enter,
            KeyCode::Char('2'),
        ] {
            press(&mut app, code);
            assert!(debugger_open(&app), "{code:?}");
        }
        assert_eq!(app.list_state.selected(), Some(2));
        assert!(!app.show_commit_diff);
    }

    /// Every key is logged with the screen it was pressed on, and a change
    /// of screen is logged too; inside the debugger keys are not logged
    /// (scrolling it would fill it).
    #[test]
    fn keys_and_screen_changes_are_logged_but_not_inside_the_debugger() {
        let mut app = app_with(linear(3), "dbg-logging");
        app.event_bus.clear();
        press(&mut app, KeyCode::Char('j'));
        app.process_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL));
        app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);
        let described: Vec<String> = app
            .event_bus
            .events()
            .iter()
            .map(|event| format!("{}|{}", event.type_tag(), event.description()))
            .collect();
        assert_eq!(
            described,
            vec![
                format!("KEY |{:<22} j", "commit-list"),
                format!("KEY |{:<22} Ctrl+x", "commit-list"),
                format!("KEY |{:<22} Ctrl+j", "commit-list"),
                "SCRN|commit-list → debugger".to_string(),
            ]
        );

        let logged = app.event_bus.events().len();
        press_all(
            &mut app,
            &[KeyCode::Char('k'), KeyCode::Char('j'), KeyCode::PageUp],
        );
        assert_eq!(app.event_bus.events().len(), logged, "no key logged");
        app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);
        let last = app.event_bus.events().back().unwrap();
        assert!(matches!(last, AppEvent::ScreenChange { .. }));
        assert_eq!(last.description(), "debugger → commit-list");
        assert_eq!(app.event_bus.events().len(), logged + 1);
    }

    /// The wheel scrolls the log like k / j.
    #[test]
    fn wheel_scrolls_the_log() {
        use crossterm::event::{MouseEvent, MouseEventKind};
        let mut app = app_with(linear(3), "dbg-wheel");
        set_screen(100, 25);
        app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);
        let wheel = |kind| MouseEvent {
            kind,
            column: 10,
            row: 10,
            modifiers: KeyModifiers::NONE,
        };
        app.handle_mouse(wheel(MouseEventKind::ScrollUp));
        app.handle_mouse(wheel(MouseEventKind::ScrollUp));
        assert_eq!(app.event_bus.scroll, 2);
        app.handle_mouse(wheel(MouseEventKind::ScrollDown));
        assert_eq!(app.event_bus.scroll, 1);
        // A click does nothing: not on the list behind either.
        app.handle_mouse(wheel(MouseEventKind::Down(
            crossterm::event::MouseButton::Left,
        )));
        assert!(debugger_open(&app));
        assert_eq!(app.event_bus.scroll, 1);
    }
}

// ── Tests: help and About ────────────────────────────────────────────────

#[cfg(test)]
mod help_tests {
    use crate::app::App;
    use crate::app::features::commit_list::testing::{
        app_with, linear, press, press_all, set_screen,
    };
    use crate::app::layout::{help_max_scroll, help_text_pane, pane_page_step};
    use crate::app::models::{ConfirmAction, Mode};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    /// The commit list on an 80x24 terminal with its help open.
    fn list_with_help(name: &str) -> App {
        let mut app = app_with(linear(5), name);
        set_screen(80, 24);
        app.list_state.select(Some(2));
        press(&mut app, KeyCode::Char('h'));
        assert!(app.show_help);
        app
    }

    /// (last scroll position, page) of the open help.
    fn scroll_range(app: &App) -> (usize, usize) {
        let popup = app.help_popup_rect().unwrap();
        (
            help_max_scroll(app.help_lines().len(), popup),
            pane_page_step(help_text_pane(popup)),
        )
    }

    /// h and ? open the help over the list without changing mode or
    /// selection; F1 does not open it there.
    #[test]
    fn h_and_question_mark_open_the_help_of_the_commit_list() {
        for open in ['h', '?'] {
            let mut app = app_with(linear(5), "help-open");
            app.list_state.select(Some(2));
            assert!(!press(&mut app, KeyCode::Char(open)));
            assert!(app.show_help, "{open:?}");
            assert_eq!(app.help_title(), "Commit List Help");
            assert!(matches!(app.mode(), Mode::Normal), "help is no mode");
            assert_eq!(app.list_state.selected(), Some(2));
        }
        // F1 is the key of the message editors only.
        let mut app = app_with(linear(5), "help-open-f1");
        press(&mut app, KeyCode::F(1));
        assert!(!app.show_help);
    }

    /// Each close key only closes the help: no quit, no move, no action on
    /// the list behind.
    #[test]
    fn help_closes_on_its_close_keys_and_nothing_else_happens() {
        for close in [
            KeyCode::Char('h'),
            KeyCode::Char('?'),
            KeyCode::F(1),
            KeyCode::Char('q'),
            KeyCode::Enter,
            KeyCode::Esc,
            KeyCode::Tab,
            KeyCode::BackTab,
        ] {
            let mut app = list_with_help("help-close");
            assert!(!press(&mut app, close), "{close:?} must not quit");
            assert!(!app.show_help, "{close:?} closes");
            assert!(matches!(app.mode(), Mode::Normal), "{close:?}");
            assert_eq!(app.list_state.selected(), Some(2), "{close:?}");
            assert!(app.drill_stack.is_empty() && !app.show_commit_diff);
        }
    }

    /// While the help is open the keys of the screen behind do nothing.
    #[test]
    fn keys_do_not_reach_the_screen_behind_the_help() {
        let mut app = list_with_help("help-swallow");
        for code in [
            KeyCode::Char('v'),
            KeyCode::Char('e'),
            KeyCode::Char('C'),
            KeyCode::Char('D'),
            KeyCode::Char('l'),
            KeyCode::Char('.'),
            KeyCode::Char(' '),
            KeyCode::Char('5'),
            KeyCode::Left,
            KeyCode::Backspace,
        ] {
            assert!(!press(&mut app, code));
            assert!(app.show_help, "{code:?} leaves the help open");
            assert!(matches!(app.mode(), Mode::Normal), "{code:?}");
        }
        assert_eq!(app.list_state.selected(), Some(2));
        assert!(!app.show_commit_diff && app.context_menu.is_none());
        // Ctrl+C quits from everywhere else; here it is one more key.
        assert!(!app.process_key(KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL
        )));
    }

    /// j / Down and k / Up scroll the help by one line; the list behind does
    /// not move.
    #[test]
    fn line_keys_scroll_the_help_and_stop_at_the_first_line() {
        let mut app = list_with_help("help-lines");
        assert!(scroll_range(&app).0 > 10, "this help is longer than the popup");
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Down);
        assert_eq!(app.help_scroll, 2);
        press(&mut app, KeyCode::Char('k'));
        assert_eq!(app.help_scroll, 1);
        press(&mut app, KeyCode::Up);
        assert_eq!(app.help_scroll, 0);
        press_all(&mut app, &[KeyCode::Up, KeyCode::Char('k')]);
        assert_eq!(app.help_scroll, 0, "stops at the first line");
        assert_eq!(app.list_state.selected(), Some(2), "the list did not move");
    }

    /// PgDn / p and PgUp / P scroll by the rows of the popup less one, and
    /// stop at both ends.
    #[test]
    fn page_keys_scroll_the_help_by_a_page() {
        let mut app = list_with_help("help-pages");
        let (last, page) = scroll_range(&app);
        assert_eq!(page, 17, "80x24: 18 rows of text, one carried over");
        press(&mut app, KeyCode::PageDown);
        assert_eq!(app.help_scroll, page);
        press(&mut app, KeyCode::Char('p'));
        assert_eq!(app.help_scroll, 2 * page, "p pages like PgDn");
        press(&mut app, KeyCode::PageUp);
        assert_eq!(app.help_scroll, page);
        press(&mut app, KeyCode::Char('P'));
        assert_eq!(app.help_scroll, 0, "P pages like PgUp");
        press(&mut app, KeyCode::PageUp);
        assert_eq!(app.help_scroll, 0, "stops at the first line");
        for _ in 0..last {
            press(&mut app, KeyCode::PageDown);
        }
        assert_eq!(app.help_scroll, last, "stops at the last line");
    }

    /// G / End jump to the last scroll position, g / Home to the first.
    #[test]
    fn end_keys_jump_to_the_last_and_the_first_line_of_the_help() {
        for (end, home) in [
            (KeyCode::Char('G'), KeyCode::Char('g')),
            (KeyCode::End, KeyCode::Home),
        ] {
            let mut app = list_with_help("help-ends");
            let (last, _) = scroll_range(&app);
            press(&mut app, end);
            assert_eq!(app.help_scroll, last, "{end:?}");
            press_all(&mut app, &[KeyCode::Char('j'), KeyCode::Down]);
            assert_eq!(app.help_scroll, last, "stops at the last line");
            press(&mut app, home);
            assert_eq!(app.help_scroll, 0, "{home:?}");
        }
    }

    /// Closed and opened again, the help starts at its first line.
    #[test]
    fn reopened_help_starts_at_the_top() {
        let mut app = list_with_help("help-reopen");
        press_all(&mut app, &[KeyCode::PageDown, KeyCode::Esc]);
        assert!(!app.show_help);
        press(&mut app, KeyCode::Char('?'));
        assert!(app.show_help);
        assert_eq!(app.help_scroll, 0);
    }

    /// A help that fits its popup does not move.
    #[test]
    fn short_help_does_not_scroll() {
        let mut app = app_with(linear(3), "help-short");
        set_screen(80, 24);
        app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);
        press(&mut app, KeyCode::Char('h'));
        assert!(app.show_help);
        assert_eq!(app.help_title(), "Debugger Help");
        press_all(
            &mut app,
            &[KeyCode::Char('j'), KeyCode::PageDown, KeyCode::Char('G')],
        );
        assert_eq!(app.help_scroll, 0);
        assert_eq!(app.event_bus.scroll, 0, "the log behind did not scroll");
        press(&mut app, KeyCode::Esc);
        assert!(!app.show_help);
        assert!(matches!(app.mode(), Mode::Debugger), "only the help closed");
    }

    /// The help is the one of the mode it is opened in.
    #[test]
    fn help_opens_in_squash_move_and_confirm_with_their_own_text() {
        let mut app = app_with(linear(4), "help-squash");
        app.list_state.select(Some(0));
        press_all(&mut app, &[KeyCode::Char('C'), KeyCode::Char('?')]);
        assert!(app.show_help);
        assert_eq!(app.help_title(), "Squash Help");
        press(&mut app, KeyCode::Char(' '));
        assert!(app.squash.as_ref().unwrap().squash_set.is_empty());
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Squash), "Esc closed the help only");

        let mut app = app_with(linear(4), "help-move");
        app.move_state = Some(crate::app::models::MoveState {
            chain: vec![0, 1, 2, 3],
            from: 0,
            pos: 0,
        });
        app.nav.push(Mode::Move);
        press(&mut app, KeyCode::Char('h'));
        assert!(app.show_help);
        assert_eq!(app.help_title(), "Move Commit Help");
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.move_state.as_ref().unwrap().pos, 0, "j scrolled the help");

        let mut app = app_with(linear(4), "help-confirm");
        app.nav.push(Mode::Confirm(ConfirmAction::Quit, true));
        press(&mut app, KeyCode::Char('h'));
        assert!(app.show_help);
        assert_eq!(app.help_title(), "Confirm Help");
        // Enter closes the help; it does not answer the question behind.
        assert!(!press(&mut app, KeyCode::Enter));
        assert!(!app.show_help);
        assert!(matches!(app.mode(), Mode::Confirm(ConfirmAction::Quit, true)));
    }

    /// In a text input `h` and `?` are letters.
    #[test]
    fn help_keys_are_text_where_text_is_typed() {
        let mut app = app_with(linear(3), "help-typing-search");
        press_all(
            &mut app,
            &[KeyCode::Char('/'), KeyCode::Char('h'), KeyCode::Char('?')],
        );
        assert!(!app.show_help);
        assert_eq!(app.search.value(app.search.field), "h?");

        let mut app = app_with(linear(3), "help-typing-edit");
        app.list_state.select(Some(0));
        press_all(
            &mut app,
            &[
                KeyCode::Char('e'),
                KeyCode::Tab,
                KeyCode::Char('h'),
                KeyCode::Char('?'),
            ],
        );
        assert!(!app.show_help);
        assert_eq!(app.edit.as_ref().unwrap().author_name, "Author 0h?");
        press(&mut app, KeyCode::F(1));
        assert!(!app.show_help, "F1 is for the message editors");

        let mut app = app_with(linear(3), "help-typing-name");
        app.list_state.select(Some(0));
        press_all(
            &mut app,
            &[KeyCode::Char('B'), KeyCode::Char('h'), KeyCode::Char('?')],
        );
        assert!(!app.show_help);
        let name = app.ref_choice.as_ref().unwrap().input.as_ref().unwrap();
        assert_eq!(name.1, "h?");
    }

    /// The message editors: F1 opens the help in both of their modes, `?`
    /// in view mode only (in edit mode it is text), `h` never (cursor left).
    #[test]
    fn message_editor_help_opens_on_f1_and_on_question_mark_in_view_mode() {
        let squash_editor = |name: &str| {
            let mut app = app_with(linear(3), name);
            app.list_state.select(Some(0));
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
            assert_eq!(app.message_editor_insert_mode(), Some(false), "view mode");
            app
        };
        let text = |app: &App| app.squash_msg.as_ref().unwrap().editor.lines.join("\n");

        let mut app = squash_editor("help-editor-view");
        let before = text(&app);
        press(&mut app, KeyCode::Char('h'));
        assert!(!app.show_help, "h moves the cursor");
        press(&mut app, KeyCode::Char('?'));
        assert!(app.show_help);
        assert_eq!(app.help_title(), "Message Editor Help");
        press(&mut app, KeyCode::Esc);
        assert!(!app.show_help);
        assert!(matches!(app.mode(), Mode::SquashMessage), "the editor stays");
        press(&mut app, KeyCode::F(1));
        assert!(app.show_help, "F1 in view mode");
        press(&mut app, KeyCode::F(1));
        assert!(!app.show_help, "F1 closes it too");
        assert_eq!(text(&app), before, "no key was typed into the message");

        let mut app = squash_editor("help-editor-insert");
        press(&mut app, KeyCode::Char('i'));
        assert_eq!(app.message_editor_insert_mode(), Some(true));
        press_all(&mut app, &[KeyCode::Char('?'), KeyCode::Char('h')]);
        assert!(!app.show_help);
        assert!(text(&app).contains("?h"), "typed: {:?}", text(&app));
        press(&mut app, KeyCode::F(1));
        assert!(app.show_help, "F1 in edit mode");
    }

    /// With the `.` menu open `h` is a key of the menu.
    #[test]
    fn help_does_not_open_over_the_context_menu() {
        let mut app = app_with(linear(3), "help-menu");
        set_screen(100, 30);
        app.list_state.select(Some(0));
        press(&mut app, KeyCode::Char('.'));
        assert!(app.context_menu.is_some());
        press_all(&mut app, &[KeyCode::Char('h'), KeyCode::Char('?')]);
        assert!(!app.show_help);
        assert!(app.context_menu.is_some());
    }

    /// The About popup: any key closes it and is not a key of the list.
    #[test]
    fn any_key_closes_about_and_does_nothing_else() {
        let mut app = app_with(linear(3), "help-about");
        app.list_state.select(Some(0));
        app.show_about = true;
        assert!(!press(&mut app, KeyCode::Char('q')));
        assert!(!app.show_about);
        app.show_about = true;
        press(&mut app, KeyCode::Char('j'));
        assert!(!app.show_about);
        assert_eq!(app.list_state.selected(), Some(0));
        app.show_about = true;
        press(&mut app, KeyCode::Char('h'));
        assert!(!app.show_about && !app.show_help);
    }
}

// ── Tests: commit list keys and the `.` menu ─────────────────────────────

#[cfg(test)]
mod commit_list_tests {
    use crate::app::App;
    use crate::app::features::commit_list::testing::{
        app_with, dirty_files, key, linear, merge_chain, press, press_all, set_screen,
    };
    use crate::app::models::{
        CommitListFocus, CommitListView, ConfirmAction, ContextMenuAction, Mode, VisibleRow,
    };
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    /// `len` commits in a line on a 100x30 terminal, the first selected.
    fn list(len: usize, name: &str) -> App {
        let mut app = app_with(linear(len), name);
        set_screen(100, 30);
        app.list_state.select(Some(0));
        app
    }

    /// The merge chain (see `merge_chain`) with commit `idx` selected.
    fn merges(idx: usize, name: &str) -> App {
        let mut app = app_with(merge_chain(), name);
        set_screen(100, 30);
        app.select_commit_idx(idx);
        app
    }

    /// A key with modifiers held.
    fn with(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    /// The status message, empty when there is none.
    fn status(app: &App) -> &str {
        app.status_message.as_deref().unwrap_or("")
    }

    /// What the rows are, in short: commit index, `+n` for a collapsed
    /// branch of n commits, `H<idx>` for the header of a merge view, `W`
    /// for the uncommitted changes.
    fn rows(app: &App) -> Vec<String> {
        app.visible
            .iter()
            .map(|row| match row {
                VisibleRow::Commit { idx, .. } => idx.to_string(),
                VisibleRow::CollapsedBranch { count, .. } => format!("+{count}"),
                VisibleRow::DrillHeader { idx, .. } => format!("H{idx}"),
                VisibleRow::WorkingTree => "W".into(),
            })
            .collect()
    }

    // ── Moving around ────────────────────────────────────────────────────

    /// j / Down and k / Up move one row; no wrap at the first or last row.
    #[test]
    fn line_keys_move_the_selection_and_stop_at_both_ends() {
        let mut app = list(3, "keys-lines");
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.list_state.selected(), Some(1));
        press(&mut app, KeyCode::Down);
        assert_eq!(app.list_state.selected(), Some(2));
        press_all(&mut app, &[KeyCode::Char('j'), KeyCode::Down]);
        assert_eq!(app.list_state.selected(), Some(2), "stops at the last row");
        press(&mut app, KeyCode::Char('k'));
        assert_eq!(app.list_state.selected(), Some(1));
        press(&mut app, KeyCode::Up);
        assert_eq!(app.list_state.selected(), Some(0));
        press_all(&mut app, &[KeyCode::Char('k'), KeyCode::Up]);
        assert_eq!(app.list_state.selected(), Some(0), "stops at the first row");
    }

    #[test]
    fn g_home_and_shift_g_end_jump_to_the_first_and_the_last_row() {
        for (top, bottom) in [
            (KeyCode::Char('g'), KeyCode::Char('G')),
            (KeyCode::Home, KeyCode::End),
        ] {
            let mut app = list(40, "keys-ends");
            app.list_state.select(Some(7));
            press(&mut app, bottom);
            assert_eq!(app.list_state.selected(), Some(39), "{bottom:?}");
            press(&mut app, top);
            assert_eq!(app.list_state.selected(), Some(0), "{top:?}");
        }
    }

    /// The last row is known only when the whole history is read.
    #[test]
    fn jump_to_the_bottom_waits_for_the_full_history() {
        let mut app = list(40, "keys-bottom-loading");
        app.history_loading = true;
        press(&mut app, KeyCode::Char('G'));
        assert_eq!(app.list_state.selected(), Some(0));
        assert_eq!(
            status(&app),
            "History still loading. Wait before jumping to bottom."
        );
        // The other moves do not wait.
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.list_state.selected(), Some(1));
    }

    /// A page is the rows of the list less one, so one row is carried over.
    #[test]
    fn page_keys_move_by_the_rows_of_the_list() {
        let mut app = list(100, "keys-pages");
        // 30 rows: title, 20 of the list (18 inside its border), 8 of
        // details, the status line.
        assert_eq!(app.commit_list_page_size(), 17);
        press(&mut app, KeyCode::PageDown);
        assert_eq!(app.list_state.selected(), Some(17));
        press(&mut app, KeyCode::Char('p'));
        assert_eq!(app.list_state.selected(), Some(34));
        press(&mut app, KeyCode::PageUp);
        assert_eq!(app.list_state.selected(), Some(17));
        press(&mut app, KeyCode::Char('P'));
        assert_eq!(app.list_state.selected(), Some(0));
        press(&mut app, KeyCode::PageUp);
        assert_eq!(app.list_state.selected(), Some(0), "stops at the first row");
        app.list_state.select(Some(95));
        press(&mut app, KeyCode::PageDown);
        assert_eq!(app.list_state.selected(), Some(99), "stops at the last row");

        // The page follows the size of the terminal.
        set_screen(100, 20);
        assert_eq!(app.commit_list_page_size(), 7);
        press(&mut app, KeyCode::PageUp);
        assert_eq!(app.list_state.selected(), Some(92));
    }

    /// Ctrl+Alt+d / Ctrl+Alt+u: half of the way to the end / to the start.
    #[test]
    fn halfway_keys_halve_the_distance_to_the_end_of_the_list() {
        let chord = KeyModifiers::CONTROL | KeyModifiers::ALT;
        let mut app = list(101, "keys-halfway");
        app.process_key(with(KeyCode::Char('d'), chord));
        assert_eq!(app.list_state.selected(), Some(50));
        app.process_key(with(KeyCode::Char('d'), chord));
        assert_eq!(app.list_state.selected(), Some(75));
        app.process_key(with(KeyCode::Char('u'), chord));
        assert_eq!(app.list_state.selected(), Some(37));
        // Ctrl alone is not the chord, and no undo either.
        app.process_key(with(KeyCode::Char('u'), KeyModifiers::CONTROL));
        app.process_key(with(KeyCode::Char('d'), KeyModifiers::CONTROL));
        assert_eq!(app.list_state.selected(), Some(37));
        assert!(matches!(app.mode(), Mode::Normal));
    }

    /// Another commit: its diff starts at the top, and its details are
    /// asked for (a moment later, so holding `j` does not read every one).
    #[test]
    fn moving_the_selection_resets_the_diff_scroll_and_asks_for_details() {
        for code in [
            KeyCode::Char('j'),
            KeyCode::Char('k'),
            KeyCode::Char('g'),
            KeyCode::Char('G'),
            KeyCode::PageDown,
            KeyCode::PageUp,
        ] {
            let mut app = list(30, "keys-move-resets");
            app.list_state.select(Some(10));
            app.commit_diff_scroll = 5;
            app.commit_diff_info_scroll = 3;
            app.selected_stats_due_at = None;
            press(&mut app, code);
            assert_ne!(app.list_state.selected(), Some(10), "{code:?}");
            assert_eq!((app.commit_diff_scroll, app.commit_diff_info_scroll), (0, 0));
            assert!(app.selected_stats_due_at.is_some(), "{code:?}");
        }
    }

    /// `}` / `{`: the next / previous commit with a branch or tag on it.
    #[test]
    fn braces_jump_between_labeled_commits() {
        let mut app = list(6, "keys-braces");
        for idx in [1, 4] {
            app.ref_labels.insert(
                format!("hash{idx}"),
                vec![crate::git::RefLabel {
                    name: format!("branch-{idx}"),
                    kind: crate::git::RefKind::Branch,
                    is_head: false,
                }],
            );
        }
        press(&mut app, KeyCode::Char('}'));
        assert_eq!(app.list_state.selected(), Some(1));
        press(&mut app, KeyCode::Char('}'));
        assert_eq!(app.list_state.selected(), Some(4));
        press(&mut app, KeyCode::Char('}'));
        assert_eq!(app.list_state.selected(), Some(4));
        assert_eq!(status(&app), "No labeled commit below.");
        press(&mut app, KeyCode::Char('{'));
        assert_eq!(app.list_state.selected(), Some(1));
        press(&mut app, KeyCode::Char('{'));
        assert_eq!(app.list_state.selected(), Some(1));
        assert_eq!(status(&app), "No labeled commit above.");
    }

    /// `[`: the first parent. `]`: the nearest child.
    #[test]
    fn brackets_jump_to_the_first_parent_and_the_nearest_child() {
        let mut app = merges(0, "keys-brackets");
        press(&mut app, KeyCode::Char('['));
        assert_eq!(app.selected_commit_index(), Some(1));
        press(&mut app, KeyCode::Char('['));
        assert_eq!(app.selected_commit_index(), Some(4), "first parent of the merge");
        press(&mut app, KeyCode::Char(']'));
        assert_eq!(app.selected_commit_index(), Some(3), "the child right above");
        press_all(&mut app, &[KeyCode::Char(']'), KeyCode::Char(']')]);
        assert_eq!(app.selected_commit_index(), Some(1));
        press_all(&mut app, &[KeyCode::Char(']'), KeyCode::Char(']')]);
        assert_eq!(app.selected_commit_index(), Some(0));
        assert_eq!(status(&app), "No child in view.");
        app.select_commit_idx(5);
        press(&mut app, KeyCode::Char('['));
        assert_eq!(app.selected_commit_index(), Some(5));
        assert_eq!(status(&app), "No parent (root commit).");
    }

    /// The keys that act on the selected commit of the list do nothing
    /// while another pane has the focus.
    #[test]
    fn list_only_keys_do_nothing_with_the_focus_in_another_pane() {
        for focus in [
            CommitListFocus::DiffInfo,
            CommitListFocus::Files,
            CommitListFocus::Diff,
        ] {
            let mut app = merges(3, "keys-focus-gate");
            app.show_commit_diff = true;
            for code in ['m', 'M', '{', '}', '[', ']', 'E', 'B', 'T'] {
                // In the diff it goes back from a jump to a line.
                if code == 'M' && focus == CommitListFocus::Diff {
                    continue;
                }
                app.commit_list_focus = focus;
                app.status_message = None;
                press(&mut app, KeyCode::Char(code));
                assert_eq!(app.selected_commit_index(), Some(3), "{code:?} {focus:?}");
                assert!(matches!(app.mode(), Mode::Normal), "{code:?} {focus:?}");
                assert_eq!(app.status_message, None, "{code:?} {focus:?}");
            }
        }
    }

    /// Keys with no meaning in the list: no move, no mode, no status text.
    #[test]
    fn unbound_keys_do_nothing() {
        let mut app = list(5, "keys-unbound");
        app.list_state.select(Some(2));
        for code in [
            KeyCode::Char('x'),
            KeyCode::Char('y'),
            KeyCode::F(9),
            KeyCode::Insert,
            KeyCode::Delete,
        ] {
            assert!(!press(&mut app, code));
            assert_eq!(app.list_state.selected(), Some(2), "{code:?}");
            assert!(matches!(app.mode(), Mode::Normal), "{code:?}");
        }
        assert_eq!(app.status_message, None);
    }

    // ── Quit, repaint ────────────────────────────────────────────────────

    /// Without `confirm_quit` both q and Ctrl+C quit at once.
    #[test]
    fn q_and_ctrl_c_quit() {
        let mut app = list(3, "keys-quit");
        assert!(press(&mut app, KeyCode::Char('q')));
        assert!(app.process_key(with(KeyCode::Char('c'), KeyModifiers::CONTROL)));
    }

    /// Setting `confirm_quit`: q asks, q again (or y) quits, n stays;
    /// Ctrl+C never asks.
    #[test]
    fn q_asks_first_when_confirm_quit_is_set() {
        let mut app = list(3, "keys-quit-confirm");
        app.confirm_quit = true;
        assert!(!press(&mut app, KeyCode::Char('q')));
        assert!(matches!(app.mode(), Mode::Confirm(ConfirmAction::Quit, true)));
        assert!(!press(&mut app, KeyCode::Char('n')));
        assert!(matches!(app.mode(), Mode::Normal));
        press(&mut app, KeyCode::Char('q'));
        assert!(press(&mut app, KeyCode::Char('q')), "q q quits");
        let mut app = list(3, "keys-quit-confirm-y");
        app.confirm_quit = true;
        press(&mut app, KeyCode::Char('q'));
        assert!(press(&mut app, KeyCode::Char('y')));
        let mut app = list(3, "keys-quit-confirm-ctrl-c");
        app.confirm_quit = true;
        assert!(app.process_key(with(KeyCode::Char('c'), KeyModifiers::CONTROL)));
    }

    /// Ctrl+L sets the repaint flag and is not taken for `l` (view cycle).
    #[test]
    fn ctrl_l_asks_for_a_full_repaint() {
        let mut app = list(3, "keys-repaint");
        assert!(!app.force_redraw);
        app.process_key(with(KeyCode::Char('l'), KeyModifiers::CONTROL));
        assert!(app.force_redraw);
        assert_eq!(app.commit_list_view, CommitListView::Focused, "not the l key");
    }

    // ── Views of the list, diff pane, focus ──────────────────────────────

    /// l goes focused → graph → simple → focused, L the other way; the
    /// selection stays.
    #[test]
    fn l_cycles_the_list_view_and_shift_l_cycles_it_back() {
        let mut app = list(3, "keys-view");
        assert_eq!(app.commit_list_view, CommitListView::Focused, "the default");
        let mut seen = Vec::new();
        for _ in 0..3 {
            press(&mut app, KeyCode::Char('l'));
            seen.push(app.commit_list_view);
        }
        assert_eq!(
            seen,
            vec![
                CommitListView::Graph,
                CommitListView::Simple,
                CommitListView::Focused
            ]
        );
        seen.clear();
        for _ in 0..3 {
            press(&mut app, KeyCode::Char('L'));
            seen.push(app.commit_list_view);
        }
        assert_eq!(
            seen,
            vec![
                CommitListView::Simple,
                CommitListView::Graph,
                CommitListView::Focused
            ]
        );
        assert_eq!(app.list_state.selected(), Some(0), "the selection stays");
    }

    /// The first line names the view and the order that `l` and `o` change.
    #[test]
    fn title_hints_name_the_view_and_the_order() {
        let mut app = list(3, "keys-view-hint");
        let hints = |app: &App| -> Vec<String> {
            let layout = app.title_layout(u16::MAX);
            layout.hints.iter().map(|(hint, _)| hint.clone()).collect()
        };
        assert!(hints(&app).contains(&"l: view focused".to_string()));
        assert!(hints(&app).contains(&format!("O: order {}", app.commit_sort.label())));
        press(&mut app, KeyCode::Char('l'));
        assert!(hints(&app).contains(&"l: view graph".to_string()));
        press(&mut app, KeyCode::Char('l'));
        assert!(hints(&app).contains(&"l: view simple".to_string()));
    }

    /// v opens the diff pane scrolled to the top; hiding it gives the focus
    /// back to the list and drops a text selection.
    #[test]
    fn v_shows_and_hides_the_diff_pane() {
        let mut app = list(3, "keys-diff");
        assert!(!app.show_commit_diff);
        app.commit_diff_scroll = 4;
        app.commit_diff_info_scroll = 2;
        press(&mut app, KeyCode::Char('v'));
        assert!(app.show_commit_diff);
        assert_eq!((app.commit_diff_scroll, app.commit_diff_info_scroll), (0, 0));
        // v with the focus in a pane: hidden, and the focus is the list's.
        app.commit_list_focus = CommitListFocus::Diff;
        app.text_selection = Some(Default::default());
        press(&mut app, KeyCode::Char('v'));
        assert!(!app.show_commit_diff);
        assert_eq!(app.commit_list_focus, CommitListFocus::List);
        assert!(app.text_selection.is_none(), "nothing stays selected");
    }

    /// Tab goes info → files → patch → list, BackTab the other way; without
    /// the diff pane there is nowhere to go.
    #[test]
    fn tab_cycles_the_focus_through_the_panes_of_the_diff() {
        use CommitListFocus::{Diff, DiffInfo, Files, List};
        let mut app = list(3, "keys-tab");
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.commit_list_focus, List, "no pane to go to");
        press(&mut app, KeyCode::Char('v'));
        let mut seen = Vec::new();
        for _ in 0..4 {
            press(&mut app, KeyCode::Tab);
            seen.push(app.commit_list_focus);
        }
        assert_eq!(seen, vec![DiffInfo, Files, Diff, List]);
        seen.clear();
        for _ in 0..4 {
            press(&mut app, KeyCode::BackTab);
            seen.push(app.commit_list_focus);
        }
        assert_eq!(seen, vec![Diff, Files, DiffInfo, List]);
        // Terminals that send Tab with Shift held instead of BackTab.
        app.process_key(with(KeyCode::Tab, KeyModifiers::SHIFT));
        assert_eq!(app.commit_list_focus, Diff);
        assert_eq!(app.list_state.selected(), Some(0), "Tab selects nothing");
    }

    /// On the "Uncommitted changes" row the Details pane takes the focus
    /// too, last in the round; without the diff pane it is the only one.
    #[test]
    fn tab_reaches_the_details_pane_on_the_uncommitted_changes_row() {
        use CommitListFocus::{Details, Diff, DiffInfo, Files, List};
        let mut app = list(3, "keys-tab-row0");
        app.set_working_tree(dirty_files());
        app.list_state.select(Some(0));
        assert!(app.working_tree_selected());
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.commit_list_focus, Details);
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.commit_list_focus, List);
        press(&mut app, KeyCode::BackTab);
        assert_eq!(app.commit_list_focus, Details);

        app.commit_list_focus = List;
        app.show_commit_diff = true;
        let mut seen = Vec::new();
        for _ in 0..5 {
            press(&mut app, KeyCode::Tab);
            seen.push(app.commit_list_focus);
        }
        assert_eq!(seen, vec![DiffInfo, Files, Diff, Details, List]);
    }

    /// The focus cannot stay in a pane that is gone: Details when a commit
    /// is selected again, Files when the diff pane is hidden.
    #[test]
    fn focus_returns_to_the_list_when_its_pane_is_gone() {
        let mut app = list(3, "keys-focus-gone");
        app.set_working_tree(dirty_files());
        app.list_state.select(Some(1));
        app.commit_list_focus = CommitListFocus::Details;
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.commit_list_focus, CommitListFocus::List);
        assert_eq!(app.list_state.selected(), Some(2), "and j moved the list");

        app.show_commit_diff = false;
        app.commit_list_focus = CommitListFocus::Files;
        press(&mut app, KeyCode::Char('k'));
        assert_eq!(app.commit_list_focus, CommitListFocus::List);
        assert_eq!(app.list_state.selected(), Some(1));
    }

    /// With the focus in the info or the patch pane the move keys scroll
    /// that pane and the selection stays.
    #[test]
    fn move_keys_scroll_the_pane_that_has_the_focus() {
        let mut app = list(5, "keys-pane-scroll");
        app.list_state.select(Some(2));
        press(&mut app, KeyCode::Char('v'));
        let (info_page, diff_page) = app.commit_diff_page_steps();
        assert!(info_page > 1 && diff_page > 1 && info_page != diff_page);

        app.commit_list_focus = CommitListFocus::Diff;
        press_all(&mut app, &[KeyCode::Char('j'), KeyCode::Down]);
        assert_eq!(app.commit_diff_scroll, 2);
        press(&mut app, KeyCode::Char('k'));
        assert_eq!(app.commit_diff_scroll, 1);
        press_all(&mut app, &[KeyCode::Up, KeyCode::Up]);
        assert_eq!(app.commit_diff_scroll, 0, "stops at the first line");
        press(&mut app, KeyCode::PageDown);
        assert_eq!(app.commit_diff_scroll, diff_page);
        press(&mut app, KeyCode::Char('p'));
        assert_eq!(app.commit_diff_scroll, 2 * diff_page);
        press(&mut app, KeyCode::Char('P'));
        assert_eq!(app.commit_diff_scroll, diff_page);
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Char('g'));
        assert_eq!(app.commit_diff_scroll, 0);
        press(&mut app, KeyCode::PageDown);
        press(&mut app, KeyCode::Home);
        assert_eq!(app.commit_diff_scroll, 0);
        assert_eq!(app.commit_diff_info_scroll, 0, "the other pane did not move");

        app.commit_list_focus = CommitListFocus::DiffInfo;
        press_all(&mut app, &[KeyCode::Down, KeyCode::Char('j')]);
        assert_eq!(app.commit_diff_info_scroll, 2);
        press(&mut app, KeyCode::Up);
        assert_eq!(app.commit_diff_info_scroll, 1);
        press(&mut app, KeyCode::PageDown);
        assert_eq!(app.commit_diff_info_scroll, 1 + info_page);
        press(&mut app, KeyCode::PageUp);
        assert_eq!(app.commit_diff_info_scroll, 1);
        press(&mut app, KeyCode::Char('g'));
        assert_eq!(app.commit_diff_info_scroll, 0);
        assert_eq!(app.commit_diff_scroll, 0);

        assert_eq!(app.list_state.selected(), Some(2), "the list did not move");
        assert_eq!(app.commit_list_focus, CommitListFocus::DiffInfo);
    }

    /// Esc: first what is selected with the mouse, then the pane focus,
    /// then one level of a merge view.
    #[test]
    fn esc_drops_a_text_selection_before_anything_else() {
        let mut app = merges(1, "keys-esc-selection");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.drill_stack.len(), 1);
        app.text_selection = Some(Default::default());
        press(&mut app, KeyCode::Esc);
        assert!(app.text_selection.is_none());
        assert_eq!(app.drill_stack.len(), 1, "still in the merge view");
        press(&mut app, KeyCode::Esc);
        assert!(app.drill_stack.is_empty());
    }

    // ── Merges: collapse, merge view, jump ───────────────────────────────

    /// Space on a merge folds its branch into one "hidden" row and unfolds
    /// it again; both are logged.
    #[test]
    fn space_collapses_and_expands_the_branch_of_a_merge() {
        let mut app = merges(1, "keys-collapse");
        app.event_bus.clear();
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(rows(&app), ["0", "1", "+2", "4", "5"]);
        assert_eq!(status(&app), "Collapsed 2 commits. Space to expand.");
        assert!(app.collapsed_merges.contains("hash1"));
        assert_eq!(app.selected_commit_index(), Some(1), "still on the merge");
        assert!(
            app.event_bus
                .events()
                .iter()
                .any(|event| event.description().ends_with("branch-collapsed(hash1)")),
            "the action is logged"
        );

        press(&mut app, KeyCode::Char(' '));
        assert_eq!(rows(&app), ["0", "1", "2", "3", "4", "5"]);
        assert_eq!(status(&app), "Branch expanded.");
        assert!(app.collapsed_merges.is_empty());
        assert!(
            app.event_bus
                .events()
                .iter()
                .any(|event| event.description().ends_with("branch-expanded(hash1)"))
        );
    }

    /// Space on the "… hidden" row expands too, and selects the merge.
    #[test]
    fn space_on_the_hidden_commits_row_expands_and_selects_the_merge() {
        let mut app = merges(1, "keys-collapse-placeholder");
        press_all(&mut app, &[KeyCode::Char(' '), KeyCode::Down]);
        assert!(matches!(
            app.visible[app.list_state.selected().unwrap()],
            VisibleRow::CollapsedBranch { count: 2, .. }
        ));
        assert_eq!(app.selected_commit_index(), None, "not a commit");
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(rows(&app), ["0", "1", "2", "3", "4", "5"]);
        assert_eq!(app.selected_commit_index(), Some(1));
    }

    /// A plain commit gets a status message; the "Uncommitted changes" row
    /// not even that.
    #[test]
    fn space_does_nothing_on_what_is_not_a_merge() {
        let mut app = merges(3, "keys-collapse-plain");
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(status(&app), "Not a merge commit.");
        assert_eq!(app.visible.len(), 6);

        app.set_working_tree(dirty_files());
        app.list_state.select(Some(0));
        app.status_message = None;
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(app.status_message, None, "row 0: nothing at all");
        assert!(app.collapsed_merges.is_empty());
    }

    /// Which commits a merge brought in is known only from the whole history.
    #[test]
    fn collapsing_waits_for_the_full_history() {
        let mut app = merges(1, "keys-collapse-loading");
        app.history_loading = true;
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(
            status(&app),
            "History still loading. Wait before collapsing branches."
        );
        assert!(app.collapsed_merges.is_empty());
    }

    /// Enter on a merge shows only its commits under a header row;
    /// Backspace returns to the merge. Neither does anything a second time.
    #[test]
    fn enter_opens_the_merge_view_and_backspace_leaves_it() {
        let mut app = merges(1, "keys-drill");
        press(&mut app, KeyCode::Enter);
        assert_eq!(rows(&app), ["H1", "2", "3"]);
        assert_eq!(app.list_state.selected(), Some(0));
        assert_eq!(
            status(&app),
            "Showing 2 commits of hash1. Esc / Backspace: back."
        );
        // The header is the merge itself: Enter on it opens nothing more.
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.drill_stack.len(), 1);
        press(&mut app, KeyCode::Backspace);
        assert!(app.drill_stack.is_empty());
        assert_eq!(rows(&app), ["0", "1", "2", "3", "4", "5"]);
        assert_eq!(app.selected_commit_index(), Some(1), "back on the merge");
        assert_eq!(status(&app), "Back from branch of hash1.");
        // Backspace at the top level: nothing to leave.
        app.status_message = None;
        press(&mut app, KeyCode::Backspace);
        assert_eq!(app.status_message, None);
        assert_eq!(app.selected_commit_index(), Some(1));
    }

    /// Enter on a commit that is no merge: no view, no mode, no message.
    #[test]
    fn enter_on_a_plain_commit_opens_nothing() {
        let mut app = merges(3, "keys-drill-plain");
        press(&mut app, KeyCode::Enter);
        assert!(app.drill_stack.is_empty());
        assert!(matches!(app.mode(), Mode::Normal));
        assert_eq!(app.status_message, None);
    }

    /// Enter on the "… hidden" row shows the hidden commits; back from
    /// them the row is selected again and the branch is still collapsed.
    #[test]
    fn enter_on_the_hidden_commits_row_opens_them() {
        let mut app = merges(1, "keys-drill-placeholder");
        press_all(&mut app, &[KeyCode::Char(' '), KeyCode::Down, KeyCode::Enter]);
        assert_eq!(rows(&app), ["H1", "2", "3"]);
        press(&mut app, KeyCode::Esc);
        assert_eq!(rows(&app), ["0", "1", "+2", "4", "5"]);
        assert_eq!(app.list_state.selected(), Some(2), "on the hidden row");
    }

    /// `\` and Shift+Enter: the merge view of the merge that brought the
    /// commit in, the commit still selected.
    #[test]
    fn backslash_and_shift_enter_open_the_merge_view_of_the_commits_merge() {
        for open in [
            key(KeyCode::Char('\\')),
            with(KeyCode::Enter, KeyModifiers::SHIFT),
        ] {
            let mut app = merges(3, "keys-drill-of");
            app.process_key(open);
            assert_eq!(rows(&app), ["H1", "2", "3"], "{open:?}");
            assert_eq!(app.selected_commit_index(), Some(3), "{open:?}");
            assert_eq!(
                status(&app),
                "Merged via hash1: 2 commits. Esc / Backspace: back."
            );
            // Again, inside: no second level of the same view.
            app.process_key(open);
            assert_eq!(app.drill_stack.len(), 1);
            assert!(status(&app).starts_with("Already showing the merge of this commit"));
            press(&mut app, KeyCode::Backspace);
            assert_eq!(app.selected_commit_index(), Some(3), "back where it was");
        }
    }

    /// `\` on a commit no merge brought in says so and opens nothing.
    #[test]
    fn merge_view_of_a_mainline_commit_does_not_exist() {
        for idx in [0, 1, 4] {
            let mut app = merges(idx, "keys-drill-of-mainline");
            press(&mut app, KeyCode::Char('\\'));
            assert!(app.drill_stack.is_empty(), "commit {idx}");
            assert_eq!(
                status(&app),
                "Commit is on the mainline — no containing merge."
            );
        }
    }

    /// `m` and `\` need the whole history: a merge further down may be the
    /// one. On the "Uncommitted changes" row they do nothing.
    #[test]
    fn merge_keys_wait_for_the_full_history_and_skip_row_0() {
        for code in ['m', '\\'] {
            let mut app = merges(3, "keys-merge-loading");
            app.history_loading = true;
            press(&mut app, KeyCode::Char(code));
            assert_eq!(
                status(&app),
                "History still loading. Wait before finding the merge point.",
                "{code:?}"
            );
            assert_eq!(app.selected_commit_index(), Some(3));
            assert!(app.drill_stack.is_empty());

            let mut app = merges(3, "keys-merge-row0");
            app.set_working_tree(dirty_files());
            app.list_state.select(Some(0));
            app.status_message = None;
            press(&mut app, KeyCode::Char(code));
            assert!(app.working_tree_selected() && app.drill_stack.is_empty());
            // `\\` there is the fold of the untracked folders, and says so.
            if code == 'm' {
                assert_eq!(app.status_message, None, "{code:?}");
            }
        }
    }

    /// m selects the merge that brought the commit in, M returns once;
    /// a mainline commit has no merge to jump to.
    #[test]
    fn m_jumps_to_the_merge_and_shift_m_jumps_back() {
        let mut app = merges(3, "keys-merge-jump");
        press(&mut app, KeyCode::Char('m'));
        assert_eq!(app.selected_commit_index(), Some(1));
        assert_eq!(status(&app), "Merged via hash1 subject-1. M: back");
        press(&mut app, KeyCode::Char('M'));
        assert_eq!(app.selected_commit_index(), Some(3));
        assert_eq!(status(&app), "Back to hash3 subject-3");
        press(&mut app, KeyCode::Char('M'));
        assert_eq!(app.selected_commit_index(), Some(3));
        assert_eq!(status(&app), "Nothing to return to: m jumps to a merge, Enter on a marked line of a diff to the commit before.");

        app.select_commit_idx(4);
        press(&mut app, KeyCode::Char('m'));
        assert_eq!(app.selected_commit_index(), Some(4));
        assert_eq!(
            status(&app),
            "On the mainline — committed directly (no PR merge)."
        );
    }

    /// `M` finds the commit again when its branch was collapsed meanwhile.
    #[test]
    fn shift_m_expands_the_branch_that_hides_the_commit() {
        let mut app = merges(3, "keys-merge-back-collapsed");
        press_all(&mut app, &[KeyCode::Char('m'), KeyCode::Char(' ')]);
        assert_eq!(rows(&app), ["0", "1", "+2", "4", "5"]);
        press(&mut app, KeyCode::Char('M'));
        assert_eq!(app.selected_commit_index(), Some(3));
        assert_eq!(status(&app), "Back to hash3 subject-3 (branch expanded)");
        assert!(app.collapsed_merges.is_empty());
    }

    // ── Order, reload ────────────────────────────────────────────────────

    /// o toggles the commit order and reloads, keeping the selected commit;
    /// a second o during the reload is refused.
    #[test]
    fn shift_o_switches_the_order_and_reads_the_history_again() {
        let mut app = list(5, "keys-order");
        app.list_state.select(Some(2));
        let before = app.commit_sort;
        press(&mut app, KeyCode::Char('O'));
        assert_ne!(app.commit_sort, before);
        assert!(app.history_loading);
        assert_eq!(
            status(&app),
            format!("Reloading history in {} order...", app.commit_sort.label())
        );
        assert!(app.commits.is_empty() && app.visible.is_empty());
        assert_eq!(
            app.pending_reselect_hash.as_deref(),
            Some("hash2"),
            "the selected commit is selected again when it is read"
        );
        // Not twice at once.
        press(&mut app, KeyCode::Char('O'));
        assert_eq!(app.commit_sort, before.toggled());
        assert_eq!(
            status(&app),
            "History still loading. Wait before changing the commit order."
        );
        assert_ne!(before.label(), before.toggled().label());
        assert_eq!(before.toggled().toggled(), before);
    }

    /// `r` / F5: the list is read again, as at the start, with everything
    /// that pointed into the old list dropped.
    #[test]
    fn r_and_f5_read_the_history_again() {
        for code in [KeyCode::Char('r'), KeyCode::F(5)] {
            let mut app = merges(3, "keys-reload");
            press(&mut app, KeyCode::Char(' ')); // not a merge: nothing
            app.select_commit_idx(1);
            press(&mut app, KeyCode::Char(' '));
            app.search.matches = vec![0, 4];
            app.select_commit_idx(4);
            let sort = app.commit_sort;
            press(&mut app, code);
            assert!(app.history_loading, "{code:?}");
            assert_eq!(status(&app), "Reloading history...");
            assert!(app.commits.is_empty() && app.visible.is_empty());
            assert!(app.collapsed_merges.is_empty() && app.drill_stack.is_empty());
            assert!(app.search.matches.is_empty() && !app.search.filter_active);
            assert_eq!(app.pending_reselect_hash.as_deref(), Some("hash4"));
            assert_eq!(app.commit_sort, sort, "the order stays");
            assert!(app.initial_history_loader_rx.is_some(), "a reading runs");

            press(&mut app, code);
            assert_eq!(status(&app), "History still loading. Wait before reloading.");
        }
    }

    // ── Edit, squash ─────────────────────────────────────────────────────

    /// e fills the edit form from the selected commit, the message field
    /// first; Esc drops the form and the selection stays.
    #[test]
    fn e_opens_the_edit_form_of_the_selected_commit() {
        let mut app = list(4, "keys-edit");
        app.list_state.select(Some(2));
        app.status_message = Some("old".into());
        press(&mut app, KeyCode::Char('e'));
        assert!(matches!(app.mode(), Mode::Edit));
        let edit = app.edit.as_ref().unwrap();
        assert_eq!(edit.message, "subject-2\n\nbody of 2", "the whole message");
        assert_eq!(edit.author_name, "Author 2");
        assert_eq!(edit.author_email, "a2@example.com");
        assert_eq!(edit.field, crate::app::models::EditField::Message);
        assert_eq!(app.status_message, None);
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Normal));
        assert!(app.edit.is_none());
        assert_eq!(app.list_state.selected(), Some(2));
    }

    /// Edit and squash rewrite history: not before all of it is read, and
    /// only for a row that is a commit.
    #[test]
    fn edit_and_squash_wait_for_the_full_history() {
        for (code, what) in [('e', "editing commits"), ('C', "starting squash")] {
            let mut app = list(4, "keys-rewrite-loading");
            app.history_loading = true;
            press(&mut app, KeyCode::Char(code));
            assert!(matches!(app.mode(), Mode::Normal), "{code:?}");
            assert_eq!(
                status(&app),
                format!("History still loading. Wait before {what}.")
            );
            assert!(app.edit.is_none() && app.squash.is_none());
        }
    }

    /// e and C are ignored on the working-tree row, a "hidden" row and the
    /// header of a merge view.
    #[test]
    fn edit_and_squash_do_nothing_on_rows_that_are_no_commit() {
        for code in ['e', 'C'] {
            // The "Uncommitted changes" row.
            let mut app = merges(1, "keys-rewrite-row0");
            app.set_working_tree(dirty_files());
            app.list_state.select(Some(0));
            press(&mut app, KeyCode::Char(code));
            assert!(matches!(app.mode(), Mode::Normal), "{code:?} on row 0");

            // The "… hidden" row of a collapsed branch.
            let mut app = merges(1, "keys-rewrite-placeholder");
            press_all(&mut app, &[KeyCode::Char(' '), KeyCode::Down]);
            press(&mut app, KeyCode::Char(code));
            assert!(matches!(app.mode(), Mode::Normal), "{code:?} on hidden");

            // The header of a merge view: read-only.
            let mut app = merges(1, "keys-rewrite-header");
            press(&mut app, KeyCode::Enter);
            assert!(matches!(app.visible[0], VisibleRow::DrillHeader { .. }));
            press(&mut app, KeyCode::Char(code));
            assert!(matches!(app.mode(), Mode::Normal), "{code:?} on header");
            assert!(app.edit.is_none() && app.squash.is_none());
        }
    }

    /// C starts the squash picker: the selected commit is the base, nothing
    /// is marked yet.
    #[test]
    fn shift_c_opens_the_squash_picker_with_the_selected_commit_as_base() {
        let mut app = list(4, "keys-squash");
        app.list_state.select(Some(1));
        press(&mut app, KeyCode::Char('C'));
        assert!(matches!(app.mode(), Mode::Squash));
        let squash = app.squash.as_ref().unwrap();
        assert_eq!(squash.base_idx, 1);
        assert!(squash.squash_set.is_empty());
        assert_eq!(
            status(&app),
            "Base: hash1 — Space: toggle squash  Enter: confirm  Esc: cancel"
        );
        assert_eq!(
            app.current_screen(),
            crate::events::models::ScreenId::SquashPicker
        );
    }

    // ── New branch / tag ─────────────────────────────────────────────────

    /// B / T open the name popup for a new branch / tag at the selected
    /// commit; not with Ctrl, and not on the working-tree row.
    #[test]
    fn b_and_t_ask_for_the_name_of_a_branch_or_tag_at_the_commit() {
        for (code, title) in [('B', "New branch"), ('T', "New tag")] {
            let mut app = list(4, "keys-new-ref");
            app.list_state.select(Some(2));
            press(&mut app, KeyCode::Char(code));
            assert!(matches!(app.mode(), Mode::RefChoice), "{code:?}");
            let choice = app.ref_choice.as_ref().unwrap();
            assert_eq!(choice.title, title);
            assert!(choice.lines[0].contains("hash2"), "{:?}", choice.lines);
            assert_eq!(choice.input.as_ref().unwrap().1, "", "an empty name");
            press(&mut app, KeyCode::Esc);
            assert!(matches!(app.mode(), Mode::Normal));
            assert_eq!(app.list_state.selected(), Some(2));

            // Ctrl+b / Ctrl+t are not these keys.
            app.process_key(with(KeyCode::Char(code), KeyModifiers::CONTROL));
            assert!(matches!(app.mode(), Mode::Normal));

            // Row 0 is no commit: nothing to put a name on.
            app.set_working_tree(dirty_files());
            app.list_state.select(Some(0));
            press(&mut app, KeyCode::Char(code));
            assert!(matches!(app.mode(), Mode::Normal), "{code:?} on row 0");
        }
    }

    // ── Uncommitted changes row ──────────────────────────────────────────

    /// Enter on row 0 opens staging instead of a merge view, also when the
    /// Details pane has the focus.
    #[test]
    fn enter_on_the_uncommitted_changes_row_opens_staging() {
        let mut app = list(3, "keys-row0-enter");
        app.set_working_tree(dirty_files());
        app.list_state.select(Some(0));
        app.commit_list_focus = CommitListFocus::Details;
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::Staging));
        assert!(app.staging.is_some());
        assert_eq!(app.commit_list_focus, CommitListFocus::List);
        assert!(app.drill_stack.is_empty());
    }

    /// Staging opens while the history is still being read: files and
    /// diffs need none of it. Only a commit waits (see staging's tests).
    #[test]
    fn staging_from_the_uncommitted_changes_row_does_not_wait_for_the_history() {
        let mut app = list(3, "keys-row0-enter-loading");
        app.set_working_tree(dirty_files());
        app.list_state.select(Some(0));
        app.history_loading = true;
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::Staging));
    }

    /// With the focus in the Details pane of row 0 the move keys scroll
    /// its file list; the selection stays on row 0.
    #[test]
    fn move_keys_scroll_the_details_of_the_uncommitted_changes() {
        let mut app = list(3, "keys-row0-details");
        let files: Vec<crate::git::FileStatus> = (0..40)
            .map(|i| crate::git::FileStatus {
                path: format!("file-{i}.rs"),
                stage_state: crate::git::StageState::Unstaged,
                status_char: 'M',
            })
            .collect();
        app.set_working_tree(files);
        app.list_state.select(Some(0));
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.commit_list_focus, CommitListFocus::Details);
        // 41 lines in a pane of 8 rows (6 inside the border).
        let last = 41 - 6;
        press_all(&mut app, &[KeyCode::Char('j'), KeyCode::Down]);
        assert_eq!(app.working_tree.details_scroll, 2);
        press(&mut app, KeyCode::Char('k'));
        assert_eq!(app.working_tree.details_scroll, 1);
        press(&mut app, KeyCode::PageDown);
        assert_eq!(app.working_tree.details_scroll, 6, "a page is 5 rows");
        press(&mut app, KeyCode::Char('P'));
        assert_eq!(app.working_tree.details_scroll, 1);
        press(&mut app, KeyCode::Char('G'));
        assert_eq!(app.working_tree.details_scroll, last);
        press_all(&mut app, &[KeyCode::Char('j'), KeyCode::Char('p')]);
        assert_eq!(app.working_tree.details_scroll, last, "stops at the end");
        press(&mut app, KeyCode::Char('g'));
        assert_eq!(app.working_tree.details_scroll, 0);
        press(&mut app, KeyCode::Up);
        assert_eq!(app.working_tree.details_scroll, 0);
        assert_eq!(app.list_state.selected(), Some(0));
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.commit_list_focus, CommitListFocus::List);
    }

    // ── Search from the list ─────────────────────────────────────────────

    /// `/` opens the search on its quick field, over the whole repository.
    #[test]
    fn slash_opens_the_search_popup_on_the_quick_field() {
        let mut app = list(4, "keys-search-open");
        press(&mut app, KeyCode::Char('/'));
        assert!(matches!(app.mode(), Mode::Search));
        assert_eq!(app.search.field, crate::app::SearchField::Quick);
        assert_eq!(app.search.scope, None, "the whole repository");
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Normal));
    }

    /// In a merge view the search is about the commits of that view.
    #[test]
    fn search_opened_in_a_merge_view_is_scoped_to_it() {
        let mut app = merges(1, "keys-search-scope");
        press_all(&mut app, &[KeyCode::Enter, KeyCode::Char('/')]);
        assert_eq!(
            app.search.scope,
            Some(("hash1".to_string(), vec![1, 2, 3]))
        );
    }

    /// n goes to the next match, N to the previous one, both wrapping;
    /// without matches n only says so.
    #[test]
    fn n_and_shift_n_walk_the_matches_around_both_ends() {
        let mut app = list(6, "keys-search-walk");
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(status(&app), "Search: no matches.");
        assert_eq!(app.list_state.selected(), Some(0));

        app.search.matches = vec![1, 3, 5];
        app.search.match_pos = 0;
        app.commit_diff_scroll = 9;
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.selected_commit_index(), Some(3));
        assert_eq!(app.status_message, None, "the status line shows the position");
        assert_eq!(app.commit_diff_scroll, 0);
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.selected_commit_index(), Some(5));
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.selected_commit_index(), Some(1), "around the end");
        press(&mut app, KeyCode::Char('N'));
        assert_eq!(app.selected_commit_index(), Some(5), "around the start");
        press(&mut app, KeyCode::Char('N'));
        assert_eq!(app.selected_commit_index(), Some(3));
    }

    /// z toggles the filter to the matched commits (the matches stay), Z
    /// forgets the search; both say so when there is nothing to act on.
    #[test]
    fn z_shows_only_the_matches_and_shift_z_clears_the_search() {
        let mut app = list(6, "keys-search-filter");
        press(&mut app, KeyCode::Char('z'));
        assert_eq!(status(&app), "No search matches to filter. /: search first.");
        assert!(!app.search.filter_active);
        press(&mut app, KeyCode::Char('Z'));
        assert_eq!(status(&app), "No active search.");

        app.search.matches = vec![1, 3, 5];
        app.select_commit_idx(3);
        press(&mut app, KeyCode::Char('z'));
        assert!(app.search.filter_active);
        assert_eq!(rows(&app), ["1", "3", "5"]);
        assert_eq!(app.selected_commit_index(), Some(3), "stays on its commit");
        assert_eq!(
            status(&app),
            "Filter: showing 3 matched commits. z: remove filter."
        );
        assert_eq!(app.list_title_suffix(), "▸ filtered 3 (z: remove) ");

        press(&mut app, KeyCode::Char('z'));
        assert!(!app.search.filter_active);
        assert_eq!(app.visible.len(), 6);
        assert_eq!(app.selected_commit_index(), Some(3));
        assert_eq!(app.search.matches, vec![1, 3, 5], "the matches stay");
        assert_eq!(app.list_title_suffix(), "");

        press_all(&mut app, &[KeyCode::Char('z'), KeyCode::Char('Z')]);
        assert!(app.search.matches.is_empty() && !app.search.filter_active);
        assert_eq!(app.visible.len(), 6);
        assert_eq!(status(&app), "Search cleared.");
    }

    /// A filter on a commit that is no match: the first match is selected.
    #[test]
    fn filter_selects_the_first_match_when_the_selected_commit_is_none() {
        let mut app = list(6, "keys-search-filter-first");
        app.search.matches = vec![2, 4];
        app.select_commit_idx(0);
        press(&mut app, KeyCode::Char('z'));
        assert_eq!(app.selected_commit_index(), Some(2));
    }

    // ── Context menu ─────────────────────────────────────────────────────

    /// The menu of the list as it opens on commit `idx` of the merge chain.
    fn menu(idx: usize, name: &str) -> App {
        let mut app = merges(idx, name);
        press(&mut app, KeyCode::Char('.'));
        assert!(app.context_menu.is_some());
        app
    }

    /// Index of the highlighted menu item.
    fn menu_selected(app: &App) -> usize {
        app.context_menu.as_ref().unwrap().selected
    }

    /// Moves the menu to `action` and presses Enter.
    fn choose(app: &mut App, action: ContextMenuAction) {
        let at = app
            .context_menu
            .as_ref()
            .unwrap()
            .actions
            .iter()
            .position(|candidate| *candidate == action)
            .unwrap();
        for _ in 0..at {
            press(app, KeyCode::Down);
        }
        assert_eq!(menu_selected(app), at);
        press(app, KeyCode::Enter);
        assert!(app.context_menu.is_none(), "Enter closes the menu");
    }

    /// `.` on a commit opens the full menu, first item selected, at the top
    /// left of the list pane.
    #[test]
    fn dot_opens_the_menu_of_the_list_at_the_list_pane() {
        use ContextMenuAction::*;
        let app = menu(3, "keys-menu-open");
        let menu = app.context_menu.as_ref().unwrap();
        assert_eq!(
            menu.actions,
            vec![
                CopyHash,
                CopyAuthor,
                CopyCommitMessage,
                CopyChangedFiles,
                CopyAllInfo,
                CopyDiffPatch,
                GotoMergeCommit,
                DrillIntoMerge,
                ViewDetails,
                ShowRefsHere,
                NewBranchHere,
                NewTagHere,
                PushUpToHere,
                Pull,
                RevertCommit,
                CompareWithDisk,
                CompareMark,
                SearchCommits,
                GoTo,
                EditCommit,
                SquashFromHere,
                DeleteCommit,
                ResetSoftHere,
            ]
        );
        assert_eq!(menu.selected, 0);
        let (list, _) = app.commit_list_regions().unwrap();
        assert_eq!((menu.x, menu.y), (list.x + 1, list.y + 1));
        assert!(matches!(app.mode(), Mode::Normal), "the menu is no mode");
    }

    /// The menu says what `v` would do now.
    #[test]
    fn menu_offers_to_hide_the_details_when_they_are_shown() {
        let mut app = merges(3, "keys-menu-hide");
        app.show_commit_diff = true;
        press(&mut app, KeyCode::Char('.'));
        let actions = &app.context_menu.as_ref().unwrap().actions;
        assert!(actions.contains(&ContextMenuAction::HideDetails));
        assert!(!actions.contains(&ContextMenuAction::ViewDetails));
    }

    /// From the info and the patch pane the menu has the copy actions
    /// (the patch pane its search first), and opens at that pane; the
    /// Files column has no menu while its files are not read.
    #[test]
    fn dot_in_a_diff_pane_opens_the_copy_menu_of_that_pane() {
        let mut app = merges(3, "keys-menu-panes");
        app.show_commit_diff = true;
        let (info, diff) = app.commit_diff_regions().unwrap();
        for (focus, pane) in [
            (CommitListFocus::DiffInfo, info),
            (CommitListFocus::Diff, diff),
        ] {
            app.commit_list_focus = focus;
            press(&mut app, KeyCode::Char('.'));
            let menu = app.context_menu.as_ref().unwrap();
            let mut actions = App::commit_copy_context_actions();
            if focus == CommitListFocus::Diff {
                actions.splice(0..0, [ContextMenuAction::FindInDiff, ContextMenuAction::GoToLine]);
                actions.push(ContextMenuAction::HideDiffWords);
            }
            assert_eq!(menu.actions, actions);
            assert_eq!((menu.x, menu.y), (pane.x + 1, pane.y + 1), "{focus:?}");
            press(&mut app, KeyCode::Esc);
            assert!(app.context_menu.is_none());
        }
        app.commit_list_focus = CommitListFocus::Files;
        press(&mut app, KeyCode::Char('.'));
        assert!(app.context_menu.is_none());
    }

    /// `.` on the "Uncommitted changes" row opens no menu.
    #[test]
    fn dot_on_a_row_that_is_no_commit_says_so() {
        let mut app = merges(1, "keys-menu-row0");
        app.set_working_tree(dirty_files());
        app.list_state.select(Some(0));
        press(&mut app, KeyCode::Char('.'));
        assert!(app.context_menu.is_none());
        assert_eq!(status(&app), "No commit selected.");
    }

    /// Up / Down (k / j) in the menu wrap around; the list behind stays.
    #[test]
    fn menu_line_keys_go_around_the_ends() {
        let mut app = menu(3, "keys-menu-lines");
        let last = app.context_menu.as_ref().unwrap().actions.len() - 1;
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(menu_selected(&app), 2);
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Char('k'));
        assert_eq!(menu_selected(&app), 0);
        press(&mut app, KeyCode::Up);
        assert_eq!(menu_selected(&app), last, "up from the first: the last");
        press(&mut app, KeyCode::Down);
        assert_eq!(menu_selected(&app), 0, "down from the last: the first");
        assert_eq!(app.selected_commit_index(), Some(3), "the list did not move");
    }

    /// The page keys move five items and do not wrap; Home / End and g / G
    /// jump to the first / last item.
    #[test]
    fn menu_page_and_end_keys_stop_at_the_ends() {
        let mut app = menu(3, "keys-menu-pages");
        let last = app.context_menu.as_ref().unwrap().actions.len() - 1;
        assert_eq!(last, 22);
        press(&mut app, KeyCode::PageDown);
        assert_eq!(menu_selected(&app), 5);
        press(&mut app, KeyCode::Char('p'));
        assert_eq!(menu_selected(&app), 10);
        press_all(&mut app, &[KeyCode::PageDown, KeyCode::PageDown, KeyCode::PageDown]);
        assert_eq!(menu_selected(&app), last, "stops at the last item");
        press(&mut app, KeyCode::PageUp);
        assert_eq!(menu_selected(&app), last - 5);
        press(&mut app, KeyCode::Char('P'));
        assert_eq!(menu_selected(&app), last - 10);
        press_all(&mut app, &[KeyCode::PageUp, KeyCode::PageUp, KeyCode::PageUp]);
        assert_eq!(menu_selected(&app), 0, "stops at the first item");
        for (end, home) in [
            (KeyCode::End, KeyCode::Home),
            (KeyCode::Char('G'), KeyCode::Char('g')),
        ] {
            press(&mut app, end);
            assert_eq!(menu_selected(&app), last, "{end:?}");
            press(&mut app, home);
            assert_eq!(menu_selected(&app), 0, "{home:?}");
        }
    }

    /// Esc, Tab and BackTab close the menu without running anything.
    #[test]
    fn esc_and_tab_close_the_menu_and_do_nothing_else() {
        for close in [KeyCode::Esc, KeyCode::Tab, KeyCode::BackTab] {
            let mut app = menu(3, "keys-menu-close");
            press(&mut app, KeyCode::Down);
            assert!(!press(&mut app, close));
            assert!(app.context_menu.is_none(), "{close:?}");
            assert_eq!(app.selected_commit_index(), Some(3));
            assert_eq!(app.commit_list_focus, CommitListFocus::List);
            assert!(!app.show_commit_diff && app.drill_stack.is_empty());
        }
    }

    /// While the menu is open every key is the menu's: the keys of the
    /// list behind do nothing, `q` does not quit.
    #[test]
    fn keys_do_not_reach_the_list_behind_the_menu() {
        let mut app = menu(3, "keys-menu-swallow");
        for code in ['q', 'v', 'e', 'C', 'D', '/', 'm', ' ', 'x'] {
            assert!(!press(&mut app, KeyCode::Char(code)), "{code:?}");
            assert!(app.context_menu.is_some(), "{code:?} leaves it open");
        }
        assert!(!app.process_key(with(KeyCode::Char('c'), KeyModifiers::CONTROL)));
        assert!(matches!(app.mode(), Mode::Normal));
        assert_eq!(app.selected_commit_index(), Some(3));
        assert!(!app.show_commit_diff);
    }

    /// A digit runs the item with that number: 1 is the first.
    #[test]
    fn a_digit_runs_the_item_with_that_number() {
        // 7: Go to merge commit.
        let mut app = menu(3, "keys-menu-digit-7");
        press(&mut app, KeyCode::Char('7'));
        assert!(app.context_menu.is_none());
        assert_eq!(app.selected_commit_index(), Some(1));
        // 8: Drill into merge.
        let mut app = menu(3, "keys-menu-digit-8");
        press(&mut app, KeyCode::Char('8'));
        assert_eq!(rows(&app), ["H1", "2", "3"]);
        assert_eq!(app.selected_commit_index(), Some(3));
        // 9: View details.
        let mut app = menu(3, "keys-menu-digit-9");
        press(&mut app, KeyCode::Char('9'));
        assert!(app.context_menu.is_none());
        assert!(app.show_commit_diff);
        // 0 is the number of no item: the menu stays.
        let mut app = menu(3, "keys-menu-digit-0");
        press(&mut app, KeyCode::Char('0'));
        assert!(app.context_menu.is_some());
        assert!(matches!(app.mode(), Mode::Normal), "0 is not the undo view here");
    }

    /// Enter runs the highlighted item: the same action its key would run.
    #[test]
    fn enter_runs_the_selected_item() {
        use crate::events::models::ScreenId;
        let mut app = menu(3, "keys-menu-enter-details");
        choose(&mut app, ContextMenuAction::ViewDetails);
        assert!(app.show_commit_diff);
        press(&mut app, KeyCode::Char('.'));
        choose(&mut app, ContextMenuAction::HideDetails);
        assert!(!app.show_commit_diff);

        let mut app = menu(3, "keys-menu-enter-merge");
        choose(&mut app, ContextMenuAction::GotoMergeCommit);
        assert_eq!(app.selected_commit_index(), Some(1));

        let mut app = menu(3, "keys-menu-enter-edit");
        choose(&mut app, ContextMenuAction::EditCommit);
        assert!(matches!(app.mode(), Mode::Edit));
        assert_eq!(app.edit.as_ref().unwrap().author_name, "Author 3");

        let mut app = menu(3, "keys-menu-enter-squash");
        choose(&mut app, ContextMenuAction::SquashFromHere);
        assert_eq!(app.current_screen(), ScreenId::SquashPicker);
        assert_eq!(app.squash.as_ref().unwrap().base_idx, 3);

        let mut app = menu(3, "keys-menu-enter-branch");
        choose(&mut app, ContextMenuAction::NewBranchHere);
        assert_eq!(app.ref_choice.as_ref().unwrap().title, "New branch");

        let mut app = menu(3, "keys-menu-enter-tag");
        choose(&mut app, ContextMenuAction::NewTagHere);
        assert_eq!(app.ref_choice.as_ref().unwrap().title, "New tag");
    }

    /// The rewriting items of the menu wait like their keys do.
    #[test]
    fn menu_edit_and_squash_wait_for_the_full_history() {
        for (action, what) in [
            (ContextMenuAction::EditCommit, "editing commits"),
            (ContextMenuAction::SquashFromHere, "starting squash"),
        ] {
            let mut app = menu(3, "keys-menu-loading");
            app.history_loading = true;
            choose(&mut app, action);
            assert!(matches!(app.mode(), Mode::Normal), "{action:?}");
            assert_eq!(
                status(&app),
                format!("History still loading. Wait before {what}.")
            );
        }
    }
}

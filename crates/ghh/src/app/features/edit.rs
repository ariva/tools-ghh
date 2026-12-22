//! Commit-edit popup: edit message, author name/email and date of a commit.
//!
//! Two modes are involved: `Mode::Edit` (the field form) and
//! `Mode::EditCommitField` (the multiline message editor opened from it).

use crate::app::App;
use crate::app::editor::MultilineEditor;
use crate::app::editor::{EditorKeyOutcome, handle_editor_key};
use crate::app::models::{ConfirmAction, EditField, Mode, VisibleRow};
use crate::events::EventTime;
use crate::events::{ActionKind, AppEvent};
use crate::git;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// Form state for the commit-edit popup (single-line fields + message preview).
pub struct EditState {
    /// The field that has the focus.
    pub field: EditField,
    /// The whole message. Shown as a preview in the form; changed only
    /// through the message editor.
    pub message: String,
    pub author_name: String,
    pub author_email: String,
    /// The commit's date as editable text (`CommitInfo::date_edit_text`).
    pub date: String,
    /// Commit's tz offset; the date field is entered/shown in this zone.
    pub offset_minutes: i32,
    /// Cursor in the focused field, in chars (not bytes).
    pub cursor: usize,
}

impl EditState {
    /// The form filled with the commit's values, focus on the message.
    /// The caller loads the full message and the e-mail first; without the
    /// full message the subject stands in.
    pub fn from_commit(commit: &git::CommitInfo) -> Self {
        let message = commit
            .full_message
            .clone()
            .unwrap_or_else(|| commit.message.clone());
        let cursor = message.chars().count();
        Self {
            field: EditField::Message,
            message,
            author_name: commit.author_name.clone(),
            author_email: commit.author_email.clone(),
            date: commit.date_edit_text().into_owned(),
            offset_minutes: commit.offset_minutes,
            cursor,
        }
    }

    /// Text of the focused field.
    pub(crate) fn current_value(&self) -> &str {
        match self.field {
            EditField::Message => &self.message,
            EditField::AuthorName => &self.author_name,
            EditField::AuthorEmail => &self.author_email,
            EditField::Date => &self.date,
        }
    }

    fn current_value_mut(&mut self) -> &mut String {
        match self.field {
            EditField::Message => &mut self.message,
            EditField::AuthorName => &mut self.author_name,
            EditField::AuthorEmail => &mut self.author_email,
            EditField::Date => &mut self.date,
        }
    }

    pub fn set_cursor_end(&mut self) {
        self.cursor = self.current_value().chars().count();
    }

    /// Insert at the cursor. The cursor counts chars; String wants a byte
    /// position, hence the lookup.
    pub fn insert_char(&mut self, c: char) {
        let cursor = self.cursor;
        let val = self.current_value_mut();
        let byte_pos = val
            .char_indices()
            .nth(cursor)
            .map(|(i, _)| i)
            .unwrap_or(val.len());
        val.insert(byte_pos, c);
        self.cursor += 1;
    }

    /// Insert pasted text: the fields are one line, so a line break becomes
    /// a space (and `\r` is dropped).
    pub fn insert_text(&mut self, text: &str) {
        for ch in text.chars() {
            match ch {
                '\r' => {}
                '\n' => self.insert_char(' '),
                c => self.insert_char(c),
            }
        }
    }

    /// Backspace.
    pub fn delete_before(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let cursor = self.cursor;
        let val = self.current_value_mut();
        let byte_pos = val
            .char_indices()
            .nth(cursor - 1)
            .map(|(i, _)| i)
            .unwrap_or(0);
        val.remove(byte_pos);
        self.cursor -= 1;
    }

    /// Delete: the char under the cursor; nothing at the end.
    pub fn delete_at(&mut self) {
        let cursor = self.cursor;
        let val = self.current_value_mut();
        let char_count = val.chars().count();
        if cursor >= char_count {
            return;
        }
        let byte_pos = val
            .char_indices()
            .nth(cursor)
            .map(|(i, _)| i)
            .unwrap_or(val.len());
        val.remove(byte_pos);
    }

    pub fn move_left(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
        }
    }

    pub fn move_right(&mut self) {
        let len = self.current_value().chars().count();
        if self.cursor < len {
            self.cursor += 1;
        }
    }
}

// ── App impl: edit mode ───────────────────────────────────────────────────────

impl App {
    /// Does the form differ from the selected commit? False when there is
    /// no form or no commit.
    fn edit_has_changes(&self) -> bool {
        let (Some(edit), Some(commit)) = (self.edit.as_ref(), self.selected_commit()) else {
            return false;
        };
        edit.message
            != commit
                .full_message
                .clone()
                .unwrap_or_else(|| commit.message.clone())
            || edit.author_name != commit.author_name
            || edit.author_email != commit.author_email
            || edit.date != commit.date_edit_text().as_ref()
    }

    /// `e`: open the edit form for the selected commit. Only a commit row:
    /// not the working tree row, a placeholder or the header of a merge view.
    pub(crate) fn enter_edit(&mut self) {
        let Some(visible_idx) = self.list_state.selected() else {
            return;
        };
        let Some(VisibleRow::Commit { idx, .. }) = self.visible.get(visible_idx) else {
            return;
        };
        let commit_idx = *idx;
        // Full message and author email are loaded lazily; fetch them now so
        // the form starts from complete data.
        if self.commits[commit_idx].full_message.is_none() {
            let hash = self.commits[commit_idx].hash.clone();
            match git::get_commit_full_message(&self.repo_path, &hash) {
                Ok(message) => self.commits[commit_idx].full_message = Some(message),
                Err(e) => {
                    self.status_message = Some(format!("Error loading commit message: {e}"));
                    return;
                }
            }
        }
        if self.commits[commit_idx].author_email.is_empty() {
            let hash = self.commits[commit_idx].hash.clone();
            match git::get_commit_author_email(&self.repo_path, &hash) {
                Ok(author_email) => self.commits[commit_idx].author_email = author_email,
                Err(e) => {
                    self.status_message = Some(format!("Error loading commit author email: {e}"));
                    return;
                }
            }
        }
        // The list has replacement characters for a name that is not UTF-8.
        if self.commits[commit_idx].author_name.contains(char::REPLACEMENT_CHARACTER)
            && let Ok(name) = git::get_commit_author_name(&self.repo_path, &self.commits[commit_idx].hash)
        {
            self.commits[commit_idx].author_name = name;
        }
        self.edit = Some(EditState::from_commit(&self.commits[commit_idx]));
        self.nav.push(Mode::Edit);
        self.status_message = None;
    }

    /// Close the form; nothing was written.
    pub(crate) fn cancel_edit(&mut self) {
        self.edit = None;
        self.nav.pop();
    }

    /// Save from the form: nothing to do without a change; otherwise ask
    /// first (No preselected), or run at once when `App::yes` is set.
    pub(crate) fn save_edit(&mut self) {
        let valid = self
            .list_state
            .selected()
            .and_then(|i| self.visible.get(i))
            .map(|r| matches!(r, VisibleRow::Commit { .. }))
            .unwrap_or(false)
            && self.edit.is_some();
        if !valid {
            self.cancel_edit();
            return;
        }
        if !self.edit_has_changes() {
            self.status_message = Some("No changes to save.".into());
            return;
        }
        if self.yes {
            self.execute_save_edit();
        } else {
            // DANGER: opens on No.
            self.nav.push(Mode::Confirm(ConfirmAction::SaveEdit, false));
        }
    }

    /// Rewrite the commit, reload history, and return to the commit list.
    /// The rewrite gives the commit and every commit above it a new hash;
    /// it is recorded, so `U` undoes it. On an error nothing is rewritten
    /// and the status line says why.
    pub(crate) fn execute_save_edit(&mut self) {
        let commit_idx = self
            .list_state
            .selected()
            .and_then(|i| self.visible.get(i))
            .and_then(|row| match row {
                VisibleRow::Commit { idx, .. } => Some(*idx),
                _ => None,
            });
        let (Some(commit_idx), Some(edit)) = (commit_idx, self.edit.take()) else {
            self.nav.reset(Mode::Normal);
            return;
        };

        // Only what was changed is passed: the rest must stay exactly as
        // it is in the commit, also text the form cannot show.
        let commit_hash = self.commits[commit_idx].hash.clone();
        let shown = EditState::from_commit(&self.commits[commit_idx]);
        let changed = |new: &String, shown: &String| (new != shown).then(|| new.clone());

        // Tip before the rewrite: what `U` (undo) goes back to.
        let before = git::head_commit_hash(&self.repo_path);
        match git::modify_commit(
            &self.repo_path,
            &commit_hash,
            changed(&edit.message, &shown.message).as_deref(),
            changed(&edit.author_name, &shown.author_name).as_deref(),
            changed(&edit.author_email, &shown.author_email).as_deref(),
            changed(&edit.date, &shown.date).as_deref(),
        ) {
            Ok(rewritten) => {
                let edited = &commit_hash[..7.min(commit_hash.len())];
                self.record_rewrite(before, format!("Edited commit {edited}"));
                self.nav.reset(Mode::Normal);
                let cursor = rewritten.get(&commit_hash).cloned();
                self.reload_after_rewrite("Commit modified successfully.".into(), &rewritten, cursor);
                self.event_bus.emit(AppEvent::Action {
                    kind: ActionKind::CommitModified,
                    screen: self.current_screen(),
                    at: EventTime::now(),
                });
            }
            Err(e) => {
                self.status_message = Some(format!("Error: {e}"));
            }
        }
        self.nav.reset(Mode::Normal);
    }

    /// Keys of the edit form. Always false: nothing here quits.
    pub(crate) fn handle_edit(&mut self, key: KeyEvent) -> bool {
        let Some(edit) = self.edit.as_mut() else {
            self.nav.reset(Mode::Normal);
            return false;
        };
        let on_message = edit.field == EditField::Message;
        // The one-line fields: Shift with the arrows selects, Ctrl+C
        // copies, Ctrl+X cuts, typing replaces what is selected.
        if !on_message {
            use crate::app::editor::line::{LineEdit, copy_key, select_key};
            let mut cursor = edit.cursor;
            let taken = copy_key(edit.current_value_mut(), &mut cursor, &mut self.input_anchor, key);
            let done = match taken {
                Some(_) => LineEdit::Moved,
                None => select_key(edit.current_value_mut(), &mut cursor, &mut self.input_anchor, key),
            };
            edit.cursor = cursor;
            if done != LineEdit::Unhandled {
                if let Some(Some(text)) = taken {
                    self.report_copy(&text, false);
                }
                return false;
            }
        }

        match key.code {
            KeyCode::Esc => self.cancel_edit(),
            // The message field is a read-only preview; Enter opens the
            // multiline editor. Other fields save on Enter.
            KeyCode::Enter => {
                if on_message {
                    self.enter_commit_field_editor();
                } else {
                    self.save_edit();
                }
            }
            KeyCode::Up | KeyCode::BackTab => {
                edit.field = edit.field.prev();
                edit.set_cursor_end();
            }
            KeyCode::Down | KeyCode::Tab => {
                edit.field = edit.field.next();
                edit.set_cursor_end();
            }
            // Single-line editing applies to every field except the preview.
            KeyCode::Char(c)
                if !on_message
                    && (key.modifiers == KeyModifiers::NONE
                        || key.modifiers == KeyModifiers::SHIFT) =>
            {
                edit.insert_char(c);
            }
            KeyCode::Backspace if !on_message => edit.delete_before(),
            KeyCode::Delete if !on_message => edit.delete_at(),
            KeyCode::Left if !on_message => edit.move_left(),
            KeyCode::Right if !on_message => edit.move_right(),
            KeyCode::Home if !on_message => edit.cursor = 0,
            KeyCode::End if !on_message => edit.set_cursor_end(),
            _ => {}
        }
        false
    }

    /// Paste into the focused single-line field. The message field takes
    /// no paste here: it is edited in the message editor.
    pub(crate) fn paste_edit_text(&mut self, text: &str) {
        if let Some(edit) = self.edit.as_mut()
            && edit.field != EditField::Message
        {
            // What is selected is replaced.
            let mut cursor = edit.cursor;
            crate::app::editor::line::cut_selection(edit.current_value_mut(), &mut cursor, &mut self.input_anchor);
            edit.cursor = cursor;
            edit.insert_text(text);
        }
    }

    // ── App impl: message editor of the edit form ────────────────

    /// Open the message editor on the form's message, in insert mode, with
    /// Save selected.
    pub(crate) fn enter_commit_field_editor(&mut self) {
        let msg = self
            .edit
            .as_ref()
            .map(|e| e.message.clone())
            .unwrap_or_default();
        let mut editor = MultilineEditor::new(&msg);
        editor.insert_mode = true;
        self.commit_msg_editor = Some(editor);
        self.editor_save_selected = true;
        self.nav.push(Mode::EditCommitField);
    }

    /// Was the message changed in the editor? Blank space at the ends does
    /// not count: the message git returns ends with a line break, the text
    /// of the editor does not. Decides whether Esc asks before it discards,
    /// and whether Save has anything to write.
    pub(crate) fn commit_field_editor_has_changes(&self) -> bool {
        let editor_text = self
            .commit_msg_editor
            .as_ref()
            .map(|editor| editor.text())
            .unwrap_or_default();
        let current = self
            .edit
            .as_ref()
            .map(|e| e.message.clone())
            .unwrap_or_default();
        editor_text.trim() != current.trim()
    }

    /// Message editor inside the commit-edit popup. Shared vim bindings live
    /// in `app/editor/keys.rs` (`handle_editor_key`); only the exit decisions
    /// are handled here.
    pub(crate) fn handle_commit_field_editor(&mut self, key: KeyEvent) -> bool {
        // History of messages: Alt+p / Alt+n, and the arrows at the ends
        // of an empty message.
        // Collected before the editor is borrowed below.
        let existing = self.existing_inputs(crate::app::editor::history::InputKind::Message);
        let Some(editor) = self.commit_msg_editor.as_mut() else {
            self.nav.pop();
            return false;
        };
        if crate::app::features::input_history::message_history_key(
            editor,
            &mut self.input_walk,
            &mut self.subject_tab,
            &self.input_history,
            &existing,
            key,
        ) {
            return false;
        }
        match handle_editor_key(editor, key) {
            EditorKeyOutcome::Handled => {}
            EditorKeyOutcome::Escape => {
                if self.commit_field_editor_has_changes() {
                    self.nav.push(Mode::Confirm(
                        ConfirmAction::DiscardEditMessageEditor,
                        false,
                    ));
                } else {
                    self.discard_commit_field_editor();
                }
            }
            EditorKeyOutcome::Submit => {
                self.activate_multiline_editor_action();
            }
            EditorKeyOutcome::SwitchButton => {
                self.editor_save_selected = !self.editor_save_selected;
            }
        }
        false
    }

    /// Save in the message editor: saves the whole edit (the other fields
    /// of the form too), after a confirm. An unchanged message only closes
    /// the editor and returns to the form.
    pub(crate) fn confirm_commit_field_editor(&mut self) {
        if !self.commit_field_editor_has_changes() {
            self.discard_commit_field_editor();
            return;
        }
        if self.yes {
            self.save_commit_field_editor_confirmed();
        } else {
            self.nav.push(Mode::Confirm(
                ConfirmAction::SaveEditFromMessageEditor,
                false,
            ));
        }
    }

    /// The confirm said yes: take the editor's text as the message, remember
    /// it for the message history, and rewrite the commit.
    pub(crate) fn save_commit_field_editor_confirmed(&mut self) {
        if let Some(editor) = self.commit_msg_editor.take() {
            let text = editor.text();
            self.remember_message(&text);
            if let Some(e) = self.edit.as_mut() {
                e.message = text;
                e.set_cursor_end();
            }
        }
        self.execute_save_edit();
    }

    /// Close the message editor without taking its text; back to the form.
    pub(crate) fn discard_commit_field_editor(&mut self) {
        self.commit_msg_editor = None;
        self.nav.pop();
    }

    /// Paste into the message editor; a paste switches it to insert mode.
    pub(crate) fn paste_commit_field_editor(&mut self, text: &str) {
        if let Some(editor) = self.commit_msg_editor.as_mut() {
            editor.insert_mode = true;
            editor.insert_text(text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?} failed");
    }

    fn commit(dir: &Path, file: &str, message: &str) {
        std::fs::write(dir.join(file), format!("{message}\n")).unwrap();
        git(dir, &["add", file]);
        git(dir, &["commit", "-qm", message]);
    }

    /// The edited commit stays selected, and a merge collapsed above it
    /// stays collapsed though the edit gave it another hash.
    #[test]
    fn selection_stays_on_the_edited_commit() {
        let dir = std::env::temp_dir().join(format!("ghh-edit-select-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q", "-b", "main"]);
        git(&dir, &["config", "user.name", "t"]);
        git(&dir, &["config", "user.email", "t@t"]);
        git(&dir, &["config", "commit.gpgsign", "false"]);
        commit(&dir, "a.txt", "root");
        git(&dir, &["checkout", "-q", "-b", "topic"]);
        commit(&dir, "t.txt", "topic 1");
        commit(&dir, "t.txt", "topic 2");
        git(&dir, &["checkout", "-q", "main"]);
        commit(&dir, "b.txt", "main 2");
        git(
            &dir,
            &["merge", "-q", "--no-ff", "-m", "merge topic", "topic"],
        );

        let mut app = App::new(dir.clone(), true);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        let commits = git::load_commits(&dir, app.commit_sort).unwrap();
        app.replace_commits(commits);
        app.list_state.select(Some(0));
        assert!(app.commits[0].is_merge);
        app.toggle_collapse();

        let root_idx = app.commits.len() - 1;
        app.select_commit_idx(root_idx);
        let row_while_collapsed = app.list_state.selected().unwrap();
        app.enter_edit();
        app.edit.as_mut().unwrap().message = "root, edited".into();
        app.execute_save_edit();

        assert_eq!(
            app.selected_commit().map(|c| c.message.as_str()),
            Some("root, edited"),
            "{:?}",
            app.status_message
        );
        // The edit rewrote the merge too: it is still collapsed, found
        // again by its place in the list.
        assert_eq!(app.collapsed_merges.len(), 1);
        assert!(app.collapsed_merges.contains(&app.commits[0].hash));
        assert_eq!(app.list_state.selected(), Some(row_while_collapsed));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod form_tests {
    use crate::app::App;
    use crate::app::features::commit_list::testing::{app_with, linear, press, press_all};
    use crate::app::models::{ConfirmAction, EditField, Mode};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    /// The edit form of commit 1 of four.
    fn form(name: &str) -> App {
        let mut app = app_with(linear(4), name);
        app.yes = false;
        app.select_commit_idx(1);
        press(&mut app, KeyCode::Char('e'));
        assert!(matches!(app.mode(), Mode::Edit));
        app
    }

    fn field(app: &App) -> EditField {
        app.edit.as_ref().unwrap().field
    }

    #[test]
    fn form_starts_on_the_message_with_the_values_of_the_commit() {
        let app = form("edit-form-start");
        let edit = app.edit.as_ref().unwrap();
        assert_eq!(edit.field, EditField::Message);
        assert_eq!(edit.message, "subject-1\n\nbody of 1");
        assert_eq!(edit.author_name, "Author 1");
        assert_eq!(edit.author_email, "a1@example.com");
        assert_eq!(edit.date, app.commits[1].date_edit_text());
        assert_eq!(
            app.current_screen(),
            crate::events::models::ScreenId::CommitEdit
        );
    }

    #[test]
    fn tab_and_arrows_walk_the_fields_around_both_ends() {
        use EditField::{AuthorEmail, AuthorName, Date, Message};
        let mut app = form("edit-form-fields");
        let mut seen = Vec::new();
        for code in [KeyCode::Tab, KeyCode::Down, KeyCode::Tab, KeyCode::Down] {
            press(&mut app, code);
            seen.push(field(&app));
        }
        assert_eq!(seen, vec![AuthorName, AuthorEmail, Date, Message]);
        seen.clear();
        for code in [KeyCode::BackTab, KeyCode::Up, KeyCode::BackTab, KeyCode::Up] {
            press(&mut app, code);
            seen.push(field(&app));
        }
        assert_eq!(seen, vec![Date, AuthorEmail, AuthorName, Message]);
        // The cursor is put at the end of the field entered.
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.edit.as_ref().unwrap().cursor, "Author 1".chars().count());
    }

    #[test]
    fn typing_edits_the_field_at_the_cursor() {
        let mut app = form("edit-form-typing");
        press(&mut app, KeyCode::Tab);
        press_all(
            &mut app,
            &[
                KeyCode::Char('!'),
                KeyCode::Home,
                KeyCode::Char('>'),
                KeyCode::Right,
                KeyCode::Delete,
                KeyCode::End,
                KeyCode::Left,
                KeyCode::Backspace,
            ],
        );
        assert_eq!(app.edit.as_ref().unwrap().author_name, ">Athor !");
        // Shift is a capital; Ctrl and Alt chords are not text.
        app.process_key(KeyEvent::new(KeyCode::Char('Z'), KeyModifiers::SHIFT));
        app.process_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL));
        app.process_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::ALT));
        assert_eq!(app.edit.as_ref().unwrap().author_name, ">Athor Z!");
        // Stops at the ends of the text.
        press_all(&mut app, &[KeyCode::Home, KeyCode::Left, KeyCode::Backspace]);
        press_all(&mut app, &[KeyCode::End, KeyCode::Right, KeyCode::Delete]);
        assert_eq!(app.edit.as_ref().unwrap().author_name, ">Athor Z!");
    }

    /// The message is shown, not typed into, in the form: its keys do
    /// nothing there.
    #[test]
    fn message_field_of_the_form_is_read_only() {
        let mut app = form("edit-form-message");
        press_all(
            &mut app,
            &[
                KeyCode::Char('x'),
                KeyCode::Backspace,
                KeyCode::Delete,
                KeyCode::Left,
                KeyCode::Home,
            ],
        );
        let edit = app.edit.as_ref().unwrap();
        assert_eq!(edit.message, "subject-1\n\nbody of 1");
        assert_eq!(edit.cursor, edit.message.chars().count());
        assert!(!app.can_paste_here(), "nothing is pasted into it either");
        app.handle_paste("pasted".into());
        assert_eq!(app.edit.as_ref().unwrap().message, "subject-1\n\nbody of 1");
    }

    /// A paste goes into the field that has the cursor, on one line.
    #[test]
    fn paste_goes_into_the_field_as_one_line() {
        let mut app = form("edit-form-paste");
        press_all(&mut app, &[KeyCode::Tab, KeyCode::Home]);
        assert!(app.can_paste_here());
        app.handle_paste("Dr.\r\n".into());
        assert_eq!(app.edit.as_ref().unwrap().author_name, "Dr. Author 1");
    }

    #[test]
    fn enter_on_the_message_opens_the_message_editor() {
        let mut app = form("edit-form-editor");
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::EditCommitField));
        let editor = app.commit_msg_editor.as_ref().unwrap();
        assert_eq!(editor.lines, vec!["subject-1", "", "body of 1"]);
        assert!(editor.insert_mode, "ready to type");
        assert!(app.editor_save_selected);
        assert_eq!(
            app.current_screen(),
            crate::events::models::ScreenId::CommitEditMessage
        );
    }

    #[test]
    fn enter_on_another_field_without_a_change_saves_nothing() {
        let mut app = form("edit-form-no-change");
        press_all(&mut app, &[KeyCode::Tab, KeyCode::Enter]);
        assert!(matches!(app.mode(), Mode::Edit));
        assert_eq!(
            app.status_message.as_deref(),
            Some("No changes to save.")
        );
    }

    /// A changed field: Enter asks before history is rewritten; No goes
    /// back to the form with what was typed.
    #[test]
    fn enter_on_a_changed_field_asks_before_rewriting() {
        let mut app = form("edit-form-confirm");
        press_all(
            &mut app,
            &[KeyCode::Tab, KeyCode::Char('!'), KeyCode::Enter],
        );
        let Mode::Confirm(action, yes) = app.mode().clone() else {
            panic!("no question: {:?}", app.mode());
        };
        assert_eq!(action, ConfirmAction::SaveEdit);
        assert!(action.is_dangerous());
        assert!(!yes, "DANGER: opens on No");
        assert_eq!(action.prompt_lines()[0], "Rewrite commit history?");
        press(&mut app, KeyCode::Char('n'));
        assert!(matches!(app.mode(), Mode::Edit));
        assert_eq!(app.edit.as_ref().unwrap().author_name, "Author 1!");
        assert_eq!(app.commits[1].author_name, "Author 1", "nothing rewritten");
    }

    #[test]
    fn esc_cancels_the_form_and_keeps_the_commit() {
        let mut app = form("edit-form-esc");
        press_all(&mut app, &[KeyCode::Tab, KeyCode::Char('!')]);
        assert!(!press(&mut app, KeyCode::Esc));
        assert!(matches!(app.mode(), Mode::Normal));
        assert!(app.edit.is_none());
        assert_eq!(app.selected_commit_index(), Some(1));
        assert_eq!(app.commits[1].author_name, "Author 1");
        // Opened again, the form starts from the commit, not from the draft.
        press(&mut app, KeyCode::Char('e'));
        assert_eq!(app.edit.as_ref().unwrap().author_name, "Author 1");
    }

    /// `q` is a letter in the form: it does not quit.
    #[test]
    fn q_is_text_in_the_form() {
        let mut app = form("edit-form-q");
        assert!(!press(&mut app, KeyCode::Char('q')), "on the message: nothing");
        press(&mut app, KeyCode::Tab);
        assert!(!press(&mut app, KeyCode::Char('q')));
        assert_eq!(app.edit.as_ref().unwrap().author_name, "Author 1q");
    }
}

/// The edit as a user does it, keys only, on a real repository.
#[cfg(test)]
mod rewrite_tests {
    use crate::app::App;
    use crate::app::features::commit_list::testing::{app_with, linear, press, press_all};
    use crate::app::models::{ConfirmAction, Mode};
    use crate::git;
    use crate::git::refs::testing::{commit, repo};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::path::{Path, PathBuf};

    /// The edit form of "work one", the commit under the tip "work two".
    fn form(name: &str) -> (App, PathBuf) {
        let dir = repo(name);
        commit(&dir, "one.txt", "work one");
        commit(&dir, "two.txt", "work two");
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        let commits = git::load_commits(&dir, app.commit_sort).unwrap();
        app.replace_commits(commits);
        let idx = app.commits.iter().position(|c| c.message == "work one");
        app.select_commit_idx(idx.unwrap());
        press(&mut app, KeyCode::Char('e'));
        assert!(matches!(app.mode(), Mode::Edit), "{:?}", app.status_message);
        (app, dir)
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    fn show(dir: &Path, rev: &str, format: &str) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["show", "-s", &format!("--format={format}"), rev])
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout)
            .unwrap()
            .trim_end()
            .to_string()
    }

    fn head(dir: &Path) -> String {
        git::head_commit_hash(dir).unwrap()
    }

    fn ctrl_s(app: &mut App) {
        app.process_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
    }

    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            press(app, KeyCode::Char(c));
        }
    }

    /// The open question; every one of the edit must start on No.
    fn question(app: &App) -> ConfirmAction {
        let Mode::Confirm(action, yes) = app.mode().clone() else {
            panic!("no question: {:?}", app.mode());
        };
        assert!(!yes, "opens on No");
        action
    }

    /// Yes rewrites that one field and nothing else, and `U` brings the
    /// old history back.
    #[test]
    fn a_confirmed_edit_changes_only_that_field_and_can_be_undone() {
        let (mut app, dir) = form("edit-author");
        let rest = "%T|%ae|%aI|%cn|%ce|%cI|%B";
        let whole = "%T|%an|%ae|%aI|%cn|%ce|%cI|%B";
        let before = head(&dir);
        let (one, two) = (show(&dir, "HEAD~1", rest), show(&dir, "HEAD", whole));
        let below = git::ref_hash(&dir, "HEAD~2");

        press_all(
            &mut app,
            &[KeyCode::Tab, KeyCode::Char('!'), KeyCode::Enter],
        );
        assert_eq!(question(&app), ConfirmAction::SaveEdit);
        assert_eq!(head(&dir), before, "nothing before the answer");
        press(&mut app, KeyCode::Char('y'));

        assert_eq!(
            app.status_message.as_deref(),
            Some("Commit modified successfully.")
        );
        assert!(matches!(app.mode(), Mode::Normal));
        assert_eq!(show(&dir, "HEAD~1", "%an"), "Tester!");
        assert_eq!(show(&dir, "HEAD~1", rest), one);
        assert_eq!(show(&dir, "HEAD", whole), two, "the commit above is kept");
        assert_eq!(
            git::ref_hash(&dir, "HEAD~2"),
            below,
            "the one below is the same"
        );

        press_all(&mut app, &[KeyCode::Char('U'), KeyCode::Char('y')]);
        assert_eq!(head(&dir), before, "{:?}", app.status_message);
        cleanup(&dir);
    }

    #[test]
    fn a_changed_date_is_written_to_both_dates() {
        let (mut app, dir) = form("edit-date");
        press(&mut app, KeyCode::BackTab);
        let length = app.edit.as_ref().unwrap().date.chars().count();
        press_all(&mut app, &vec![KeyCode::Backspace; length]);
        type_text(&mut app, "2020-02-03 04:05:06");
        press_all(&mut app, &[KeyCode::Enter, KeyCode::Char('y')]);
        let (author, committer) = (show(&dir, "HEAD~1", "%ai"), show(&dir, "HEAD~1", "%ci"));
        assert!(author.starts_with("2020-02-03 04:05:06"), "{author}");
        assert_eq!(committer, author);
        cleanup(&dir);
    }

    /// A refused edit: history, files and the undo journal stay as they are.
    #[test]
    fn a_date_that_cannot_be_read_rewrites_nothing() {
        let (mut app, dir) = form("edit-bad-date");
        let before = head(&dir);
        let entries = app.undo.entries().len();
        press(&mut app, KeyCode::BackTab);
        type_text(&mut app, "nonsense");
        press_all(&mut app, &[KeyCode::Enter, KeyCode::Char('y')]);
        let status = app.status_message.clone().unwrap();
        assert!(status.starts_with("Error: "), "{status}");
        assert_eq!(head(&dir), before);
        assert_eq!(app.undo.entries().len(), entries);
        assert!(matches!(app.mode(), Mode::Normal));
        cleanup(&dir);
    }

    /// No keeps the editor with its text; Yes writes the message together
    /// with the other fields of the form.
    #[test]
    fn the_message_editor_asks_then_saves_the_whole_form() {
        let (mut app, dir) = form("edit-message");
        let before = head(&dir);
        press_all(
            &mut app,
            &[
                KeyCode::Tab,
                KeyCode::Char('!'),
                KeyCode::BackTab,
                KeyCode::Enter,
            ],
        );
        type_text(&mut app, " more");
        app.handle_paste(" pasted".into());
        ctrl_s(&mut app);
        assert_eq!(question(&app), ConfirmAction::SaveEditFromMessageEditor);
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::EditCommitField));
        assert_eq!(
            app.commit_msg_editor.as_ref().unwrap().text(),
            "work one more pasted"
        );
        assert_eq!(head(&dir), before, "Enter on No rewrites nothing");

        ctrl_s(&mut app);
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(
            show(&dir, "HEAD~1", "%an|%B"),
            "Tester!|work one more pasted"
        );
        assert_eq!(show(&dir, "HEAD", "%s"), "work two");
        assert!(app.commit_msg_editor.is_none() && app.edit.is_none());
        cleanup(&dir);
    }

    /// Esc and the Cancel button: without a change the editor closes, with
    /// one it asks. Discarded text does not reach the form.
    #[test]
    fn leaving_the_message_editor_asks_only_about_changed_text() {
        let (mut app, dir) = form("edit-discard");
        let before = head(&dir);
        press_all(&mut app, &[KeyCode::Enter, KeyCode::Esc, KeyCode::Esc]);
        assert!(matches!(app.mode(), Mode::Edit), "unchanged: closed");

        press(&mut app, KeyCode::Enter);
        type_text(&mut app, "x");
        press_all(&mut app, &[KeyCode::Esc, KeyCode::Esc]);
        assert_eq!(question(&app), ConfirmAction::DiscardEditMessageEditor);
        press(&mut app, KeyCode::Char('n'));
        assert!(app.commit_msg_editor.is_some(), "No keeps the text");

        press(&mut app, KeyCode::Tab);
        ctrl_s(&mut app);
        assert_eq!(question(&app), ConfirmAction::DiscardEditMessageEditor);
        press(&mut app, KeyCode::Char('y'));
        assert!(matches!(app.mode(), Mode::Edit));
        assert_eq!(app.edit.as_ref().unwrap().message.trim(), "work one");
        assert_eq!(head(&dir), before);
        cleanup(&dir);
    }

    /// `--yes`: both ways to save run without a question.
    #[test]
    fn with_yes_set_the_edit_is_saved_at_once() {
        let (mut app, dir) = form("edit-yes");
        app.yes = true;
        press_all(
            &mut app,
            &[KeyCode::Tab, KeyCode::Char('!'), KeyCode::Enter],
        );
        assert_eq!(show(&dir, "HEAD~1", "%an"), "Tester!");
        press_all(
            &mut app,
            &[KeyCode::Char('e'), KeyCode::Enter, KeyCode::Char('!')],
        );
        ctrl_s(&mut app);
        assert_eq!(show(&dir, "HEAD~1", "%an|%s"), "Tester!|work one!");
        cleanup(&dir);
    }

    /// The form must not open on half of the data: saving it would write
    /// the gap into the commit.
    #[test]
    fn the_form_stays_closed_when_the_commit_cannot_be_read() {
        let mut app = app_with(linear(2), "edit-unreadable");
        app.select_commit_idx(0);
        app.commits[0].author_email.clear();
        press(&mut app, KeyCode::Char('e'));
        assert!(app.edit.is_none());
        assert!(
            app.status_message
                .as_deref()
                .unwrap()
                .starts_with("Error loading commit author email")
        );

        app.commits[0].full_message = None;
        press(&mut app, KeyCode::Char('e'));
        assert!(app.edit.is_none());
        assert!(
            app.status_message
                .as_deref()
                .unwrap()
                .starts_with("Error loading commit message")
        );
    }

    /// Nothing to write: no question, and with `--yes` no rewrite either.
    #[test]
    fn saving_an_unchanged_message_rewrites_nothing() {
        let (mut app, dir) = form("edit-message-same");
        let before = head(&dir);
        for yes in [false, true] {
            app.yes = yes;
            press(&mut app, KeyCode::Enter);
            assert!(matches!(app.mode(), Mode::EditCommitField));
            ctrl_s(&mut app);
            assert!(matches!(app.mode(), Mode::Edit), "{:?}", app.mode());
            assert!(app.commit_msg_editor.is_none());
            assert_eq!(head(&dir), before);
        }
        cleanup(&dir);
    }
}

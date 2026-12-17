//! Interactive squash: pick a base commit plus commits to absorb into it
//! (`Mode::Squash`), then edit the combined message (`Mode::SquashMessage`).

use crate::app::App;
use crate::app::editor::MultilineEditor;
use crate::app::editor::{EditorKeyOutcome, handle_editor_key};
use crate::app::models::{ConfirmAction, Mode, SquashState, VisibleRow};
use crate::events::EventTime;
use crate::events::{ActionKind, AppEvent};
use crate::git;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::HashSet;

/// Squash-specific state: wraps the generic editor and carries squash metadata.
pub struct SquashMessageState {
    /// The editor showing the combined message, `#` separator lines included.
    pub editor: MultilineEditor,
    /// The commit that is kept and takes the others in.
    pub base_hash: String,
    /// The commits squashed into the base, in list order (newest first).
    pub squash_hashes: Vec<String>,
    /// The message as first proposed, `#` lines stripped: what "changed"
    /// is measured against.
    pub original_message: String,
}

impl SquashMessageState {
    /// `initial_lines` is the proposed text, with `#` separator lines.
    pub fn new(base_hash: String, squash_hashes: Vec<String>, initial_lines: Vec<String>) -> Self {
        let original_message = initial_lines
            .iter()
            .filter(|line| !line.starts_with('#'))
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_string();
        Self {
            // Opens in view mode, unlike the other message editors: the
            // combined message is usually right as it is, so Enter saves it.
            editor: MultilineEditor::from_lines(initial_lines),
            base_hash,
            squash_hashes,
            original_message,
        }
    }

    /// Return the combined message, stripping `#`-comment lines.
    pub fn combined_message(&self) -> String {
        self.editor
            .lines
            .iter()
            .filter(|l| !l.starts_with('#'))
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_string()
    }
}

// ── App impl: squash mode ─────────────────────────────────────────────────────

impl App {
    /// `C`: open the squash picker with the selected commit as the base
    /// (the one that is kept). Only on a commit row.
    pub(crate) fn enter_squash(&mut self) {
        let base_idx = match self.list_state.selected().and_then(|i| self.visible.get(i)) {
            Some(VisibleRow::Commit { idx, .. }) => *idx,
            _ => return,
        };
        self.squash = Some(SquashState {
            base_idx,
            squash_set: HashSet::new(),
        });
        self.nav.push(Mode::Squash);
        self.status_message = Some(format!(
            "Base: {} — Space: toggle squash  Enter: confirm  Esc: cancel",
            self.commits[base_idx].short_hash()
        ));
    }

    /// Status line of the picker: the base and how many commits are marked.
    fn squash_status(&self, base_idx: usize, selected: usize) -> String {
        format!(
            "Base: {}  │  {} commit{} selected for squash",
            self.commits[base_idx].short_hash(),
            selected,
            if selected == 1 { "" } else { "s" }
        )
    }

    /// Keys of the squash picker. True = quit ghh (q, Ctrl+C).
    pub(crate) fn handle_squash(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Char('q') => return true,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return true,
            // Leave the picker: the cursor goes back to the base commit.
            KeyCode::Esc => {
                let base_idx = self.squash.as_ref().map(|sq| sq.base_idx);
                self.squash = None;
                self.nav.pop();
                self.status_message = None;
                if let Some(idx) = base_idx {
                    self.select_commit_idx(idx);
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.move_down();
                self.schedule_selected_stats_load();
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.move_up();
                self.schedule_selected_stats_load();
            }
            KeyCode::Char('g') | KeyCode::Home => {
                self.move_top();
                self.schedule_selected_stats_load();
            }
            KeyCode::Char('G') | KeyCode::End => {
                self.move_bottom();
                self.schedule_selected_stats_load();
            }
            // p / P page like PgDn / PgUp, as in the commit list.
            KeyCode::PageDown | KeyCode::Char('p') => {
                self.move_page_down(self.commit_list_page_size());
                self.schedule_selected_stats_load();
            }
            KeyCode::PageUp | KeyCode::Char('P') => {
                self.move_page_up(self.commit_list_page_size());
                self.schedule_selected_stats_load();
            }
            KeyCode::Char(' ') => self.toggle_squash_mark(),
            // The diff pane may be open from the commit list; v is the
            // only key that shows or hides it, here as there.
            KeyCode::Char('v') => self.toggle_commit_diff(),
            KeyCode::Enter => self.open_squash_message_editor(),
            _ => {}
        }
        false
    }

    /// Mark/unmark the selected commit for squashing into the base.
    fn toggle_squash_mark(&mut self) {
        let Some(commit_idx) = self
            .list_state
            .selected()
            .and_then(|i| self.visible.get(i))
            .and_then(|row| match row {
                VisibleRow::Commit { idx, .. } => Some(*idx),
                _ => None,
            })
        else {
            return;
        };
        let Some(sq) = self.squash.as_mut() else {
            return;
        };
        if commit_idx == sq.base_idx {
            self.status_message = Some("Cannot mark the base commit for squash.".into());
            return;
        }
        if !sq.squash_set.remove(&commit_idx) {
            sq.squash_set.insert(commit_idx);
        }
        let (base_idx, selected) = (sq.base_idx, sq.squash_set.len());
        self.status_message = Some(self.squash_status(base_idx, selected));
    }

    /// Continue from the picker to the combined-message editor.
    fn open_squash_message_editor(&mut self) {
        let Some(sq) = &self.squash else { return };
        if sq.squash_set.is_empty() {
            self.status_message = Some("Select commits to squash with Space first.".into());
            return;
        }
        let base_idx = sq.base_idx;
        let base_hash = self.commits[base_idx].hash.clone();
        let mut squash_idxs: Vec<usize> = sq.squash_set.iter().copied().collect();
        // A set has no order: sort, so the messages come in list order.
        squash_idxs.sort_unstable();
        let squash_hashes: Vec<String> = squash_idxs
            .iter()
            .map(|&i| self.commits[i].hash.clone())
            .collect();
        let initial_lines = self.build_squash_message_lines(base_idx, &squash_hashes);
        self.squash_msg = Some(SquashMessageState::new(
            base_hash,
            squash_hashes,
            initial_lines,
        ));
        self.editor_save_selected = true;
        self.nav.push(Mode::SquashMessage);
    }

    /// Base message first, then each squashed commit's message under a
    /// `# --- <hash> ---` comment separator.
    pub(crate) fn build_squash_message_lines(
        &self,
        base_idx: usize,
        squash_hashes: &[String],
    ) -> Vec<String> {
        // The list has replacement characters for a subject that is not
        // UTF-8; the whole message is read as far as anyone can.
        let subject = |commit: &git::CommitInfo| {
            let whole = (commit.message.contains(char::REPLACEMENT_CHARACTER))
                .then(|| git::get_commit_full_message(&self.repo_path, &commit.hash).ok());
            let first = whole.flatten().and_then(|text| text.trim_start().lines().next().map(String::from));
            first.unwrap_or_else(|| commit.message.clone())
        };
        let mut lines = vec![subject(&self.commits[base_idx])];
        for hash in squash_hashes {
            if let Some(c) = self.commit_by_hash(hash) {
                lines.push(format!("# --- {} ---", c.short_hash()));
                lines.push(subject(c));
            }
        }
        lines
    }

    // ── App impl: squash message editor ────────────────

    /// Keys of the combined-message editor. True = quit ghh (Ctrl+C).
    pub(crate) fn handle_squash_message(&mut self, key: KeyEvent) -> bool {
        // History of messages: Alt+p / Alt+n, and the arrows at the ends
        // of an empty message.
        // Collected before the editor is borrowed below.
        let existing = self.existing_inputs(crate::app::editor::history::InputKind::Message);
        let Some(state) = self.squash_msg.as_mut() else {
            self.nav.reset(Mode::Normal);
            return false;
        };
        if crate::app::features::input_history::message_history_key(
            &mut state.editor,
            &mut self.input_walk,
            &mut self.subject_tab,
            &self.input_history,
            &existing,
            key,
        ) {
            return false;
        }
        match handle_editor_key(&mut state.editor, key) {
            EditorKeyOutcome::Handled => {}
            EditorKeyOutcome::Quit => return true,
            EditorKeyOutcome::Escape => self.cancel_multiline_editor(),
            EditorKeyOutcome::Submit => {
                self.activate_multiline_editor_action();
            }
            EditorKeyOutcome::SwitchButton => {
                self.editor_save_selected = !self.editor_save_selected;
            }
        }
        false
    }

    /// Was the proposed message changed (comment lines aside)? Decides
    /// whether Esc asks before it discards.
    pub(crate) fn squash_message_has_changes(&self) -> bool {
        self.squash_msg
            .as_ref()
            .map(|state| state.combined_message() != state.original_message)
            .unwrap_or(false)
    }

    /// Close the message editor and return to the picker, marks kept, with
    /// the cursor on the base.
    pub(crate) fn discard_squash_message_editor(&mut self) {
        self.squash_msg = None;
        self.nav.pop();
        if let Some(sq) = &self.squash {
            let base_idx = sq.base_idx;
            self.select_commit_idx(base_idx);
        }
    }

    /// Paste into the message editor; a paste switches it to insert mode.
    pub(crate) fn paste_squash_message_editor(&mut self, text: &str) {
        if let Some(state) = self.squash_msg.as_mut() {
            state.editor.insert_mode = true;
            state.editor.insert_text(text);
        }
    }

    /// Save in the message editor: an empty message is refused; otherwise
    /// the editor closes and the squash is confirmed (Yes preselected), or
    /// runs at once when `App::yes` is set.
    pub(crate) fn squash_msg_confirm(&mut self) {
        let Some(s) = self.squash_msg.as_ref() else {
            return;
        };
        let msg = s.combined_message();
        if msg.is_empty() {
            self.status_message = Some("Message cannot be empty.".into());
            return;
        }
        let base_hash = s.base_hash.clone();
        let squash_hashes = s.squash_hashes.clone();
        self.squash_msg = None;
        // Close the editor first so the Confirm popup opens over the picker.
        self.nav.pop();
        if self.yes {
            self.execute_squash_with_message(base_hash, squash_hashes, msg);
        } else {
            self.nav.push(Mode::Confirm(
                ConfirmAction::Squash {
                    base_hash,
                    squash_hashes,
                    message: msg,
                },
                // DANGER: opens on No, as every question that rewrites
                // history does.
                false,
            ));
        }
    }

    // ── App impl: running the squash ────────────────

    /// Squash `squash_hashes` into `base_hash` under `message`, reload the
    /// list and select the resulting commit. History is rewritten; the
    /// rewrite is recorded, so `U` undoes it. On an error (see
    /// `git::squash_commits` for what is refused) the status line says
    /// why. Either way squash mode ends.
    pub(crate) fn execute_squash_with_message(
        &mut self,
        base_hash: String,
        squash_hashes: Vec<String>,
        message: String,
    ) {
        self.remember_message(&message);
        let n = squash_hashes.len();
        // Tip before the rewrite: what `U` (undo) goes back to.
        let before = git::head_commit_hash(&self.repo_path);
        match git::squash_commits(&self.repo_path, &base_hash, &squash_hashes, &message) {
            Ok(()) => match git::load_commits(&self.repo_path, self.commit_sort) {
                Ok(commits) => {
                    self.record_rewrite(before, format!("Squashed {} commits", n + 1));
                    // The squashed commit sits where the newest commit of
                    // the range was: n commits above the oldest one.
                    let oldest = (self.squash.as_ref()).map(|sq| {
                        (sq.squash_set.iter().copied())
                            .chain(std::iter::once(sq.base_idx))
                            .max()
                            .unwrap_or(sq.base_idx)
                    });
                    let squashed_idx = oldest.map_or(0, |oldest| oldest.saturating_sub(n));
                    // Where a commit of the old list is now: the range
                    // is one commit, what is below it moved up by n.
                    let moved = move |idx: usize| match oldest {
                        Some(oldest) if idx > oldest => idx - n,
                        _ => idx.min(squashed_idx),
                    };
                    let as_expected = oldest.is_some() && commits.len() + n == self.commits.len();
                    let lost = self.replace_commits_moved(
                        commits,
                        as_expected.then_some(&moved as &dyn Fn(usize) -> usize),
                    );
                    // A commit index, not a row: the "Uncommitted changes"
                    // row and a collapsed merge shift the rows.
                    self.select_commit_idx(squashed_idx.min(self.commits.len().saturating_sub(1)));
                    self.status_message = Some(format!(
                        "Squashed {} commit{} successfully.{lost}",
                        n,
                        if n == 1 { "" } else { "s" }
                    ));
                    self.event_bus.emit(AppEvent::Action {
                        kind: ActionKind::CommitSquashed { count: n },
                        screen: self.current_screen(),
                        at: EventTime::now(),
                    });
                }
                Err(e) => {
                    self.status_message = Some(format!("Squashed but reload failed: {e}"));
                }
            },
            Err(e) => {
                self.status_message = Some(format!("Squash error: {e}"));
            }
        }
        self.squash = None;
        self.nav.reset(Mode::Normal);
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

    /// Squash started on line 1 ends on line 1, also with the "Uncommitted
    /// changes" row above it: the target is a commit, not a row number.
    #[test]
    fn selection_returns_to_the_squashed_commit() {
        let dir = std::env::temp_dir().join(format!("ghh-squash-select-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q", "-b", "main"]);
        git(&dir, &["config", "user.name", "t"]);
        git(&dir, &["config", "user.email", "t@t"]);
        git(&dir, &["config", "commit.gpgsign", "false"]);
        for i in 1..=4 {
            std::fs::write(dir.join("a.txt"), format!("{i}\n")).unwrap();
            git(&dir, &["add", "a.txt"]);
            git(&dir, &["commit", "-qm", &format!("commit {i}")]);
        }
        // Untracked file: row 0 is shown, rows and commit indices differ.
        std::fs::write(dir.join("untracked.txt"), "x\n").unwrap();

        let mut app = App::new(dir.clone(), true);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        let commits = git::load_commits(&dir, app.commit_sort).unwrap();
        app.replace_commits(commits);
        app.set_working_tree(git::load_status(&dir).unwrap());
        assert!(app.working_tree_row_shown());

        // Line 1 (newest commit) is the base, line 2 is folded into it.
        app.select_commit_idx(0);
        assert_eq!(app.list_state.selected(), Some(1));
        app.enter_squash();
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        // The picker pages like the commit list: PgDn / PgUp and p / P.
        app.handle_squash(key(KeyCode::PageDown));
        assert_eq!(app.list_state.selected(), Some(4), "last commit");
        app.handle_squash(key(KeyCode::Char('P')));
        assert_eq!(app.list_state.selected(), Some(0));
        app.handle_squash(key(KeyCode::Char('p')));
        app.handle_squash(key(KeyCode::PageUp));
        assert_eq!(app.list_state.selected(), Some(0));
        assert!(matches!(app.mode(), Mode::Squash));
        app.select_commit_idx(0);
        app.handle_squash(key(KeyCode::Down));
        app.handle_squash(key(KeyCode::Char(' ')));
        let base = app.commits[0].hash.clone();
        let folded = vec![app.commits[1].hash.clone()];
        app.execute_squash_with_message(base, folded, "squashed".into());

        assert_eq!(app.commits.len(), 3, "{:?}", app.status_message);
        assert_eq!(app.list_state.selected(), Some(1), "back on line 1");
        assert_eq!(
            app.selected_commit().map(|c| c.message.as_str()),
            Some("squashed")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Help in a message editor: ? in view mode, F1 in both; in edit mode
    /// ? is text. Closing it leaves the text, the cursor and the mode.
    #[test]
    fn editor_has_its_own_help() {
        let mut app = app_in_squash_editor("help");
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let text = |app: &App| app.squash_msg.as_ref().unwrap().editor.text();
        let insert = |app: &App| app.squash_msg.as_ref().unwrap().editor.insert_mode;
        let before = text(&app);
        assert!(!insert(&app), "the squash editor opens in view mode");

        app.process_key(key(KeyCode::Char('?')));
        assert!(app.show_help);
        assert_eq!(app.help_title(), "Message Editor Help");
        let lines = app.help_lines().join("\n");
        for part in [
            "── Edit mode [INSERT] ──",
            "── View mode [VIEW ONLY] ──",
            "cc, dd     cut the line: removed, kept for paste",
            "yy         copy the line",
            "p / P      paste the kept line below / above this line",
            "Alt+↓ / Alt+↑   move the line down / up (also Alt+j / Alt+k)",
            "Ctrl+Shift+Enter, Ctrl+S   execute the selected button",
            "? , F1     this help",
        ] {
            assert!(lines.contains(part), "{part:?} missing in\n{lines}");
        }
        // While it is open the editor gets no key: dd deletes nothing.
        app.process_key(key(KeyCode::Char('d')));
        app.process_key(key(KeyCode::Char('d')));
        assert_eq!(text(&app), before);
        // ? closes it again; so do F1 and Esc, and Esc is not the editor's.
        app.process_key(key(KeyCode::Char('?')));
        assert!(!app.show_help && matches!(app.mode(), Mode::SquashMessage));
        app.process_key(key(KeyCode::F(1)));
        assert!(app.show_help);
        app.process_key(key(KeyCode::Esc));
        assert!(!app.show_help && matches!(app.mode(), Mode::SquashMessage));
        assert_eq!(text(&app), before);

        // Edit mode: ? is a character of the message, F1 is help.
        app.process_key(key(KeyCode::Char('A')));
        assert!(insert(&app));
        app.process_key(key(KeyCode::Char('?')));
        assert!(!app.show_help);
        assert_eq!(text(&app), format!("{before}?"));
        app.process_key(key(KeyCode::F(1)));
        assert!(app.show_help);
        app.process_key(key(KeyCode::F(1)));
        assert!(!app.show_help && insert(&app), "back in edit mode");
        assert_eq!(text(&app), format!("{before}?"));
        // h in view mode is still cursor left, not help.
        app.process_key(key(KeyCode::Esc));
        app.process_key(key(KeyCode::Char('h')));
        assert!(!app.show_help);
    }

    /// The squash editor behind its popup, with nothing to squash for real.
    fn app_in_squash_editor(name: &str) -> App {
        let dir = std::env::temp_dir().join(format!("ghh-squash-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(dir.clone(), false);
        // Nothing is left behind in the temp folder: the app needs it
        // only to start.
        let _ = std::fs::remove_dir(&dir);
        app.squash_msg = Some(SquashMessageState::new(
            "base".into(),
            vec!["folded".into()],
            vec!["message".into()],
        ));
        app.editor_save_selected = true;
        app.nav.push(Mode::Squash);
        app.nav.push(Mode::SquashMessage);
        app
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl_shift_enter() -> KeyEvent {
        KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL | KeyModifiers::SHIFT)
    }

    /// Opens in view mode; `i` starts editing, where Enter adds a line and
    /// Ctrl+Shift+Enter executes Save, which asks before it rewrites history.
    #[test]
    fn squash_editor_enter_adds_a_line_and_ctrl_shift_enter_saves() {
        let mut app = app_in_squash_editor("save");
        fn editor(app: &App) -> &MultilineEditor {
            &app.squash_msg.as_ref().unwrap().editor
        }
        assert!(!editor(&app).insert_mode, "opens in view mode");
        app.handle_squash_message(key(KeyCode::Char('i')));
        assert!(editor(&app).insert_mode);
        app.handle_squash_message(key(KeyCode::Enter));
        assert_eq!(editor(&app).lines.len(), 2);
        assert!(matches!(app.mode(), Mode::SquashMessage));

        app.handle_squash_message(ctrl_shift_enter());
        assert!(
            matches!(
                app.mode(),
                Mode::Confirm(ConfirmAction::Squash { .. }, false)
            ),
            "Save goes to the confirm popup, which opens on No"
        );
    }

    /// Tab moves to Cancel; executing it closes an unchanged editor and
    /// asks first when the text was changed.
    #[test]
    fn squash_editor_tab_selects_cancel() {
        let mut app = app_in_squash_editor("cancel");
        app.handle_squash_message(key(KeyCode::Tab));
        assert!(!app.editor_save_selected);
        app.handle_squash_message(ctrl_shift_enter());
        assert!(app.squash_msg.is_none(), "unchanged: closed at once");
        assert!(matches!(app.mode(), Mode::Squash));

        let mut app = app_in_squash_editor("cancel-changed");
        app.handle_squash_message(key(KeyCode::Char('i')));
        app.handle_squash_message(key(KeyCode::Char('x')));
        app.handle_squash_message(key(KeyCode::Tab));
        app.handle_squash_message(ctrl_shift_enter());
        assert!(
            matches!(
                app.mode(),
                Mode::Confirm(ConfirmAction::DiscardSquashMessageEditor, false)
            ),
            "changed text: asks, default No"
        );
        assert!(app.squash_msg.is_some());
    }

    /// As opened, in view mode: Enter executes Save without editing.
    #[test]
    fn squash_editor_view_mode_enter_executes() {
        let mut app = app_in_squash_editor("view");
        app.handle_squash_message(key(KeyCode::Enter));
        assert!(matches!(
            app.mode(),
            Mode::Confirm(ConfirmAction::Squash { .. }, false)
        ));
        // DANGER: Enter takes the highlighted No and nothing is squashed.
        app.process_key(key(KeyCode::Enter));
        assert!(!matches!(app.mode(), Mode::Confirm(..)));
    }
}

#[cfg(test)]
mod picker_tests {
    use crate::app::App;
    use crate::app::features::commit_list::testing::{
        app_with, dirty_files, linear, merge_chain, press, press_all, set_screen,
    };
    use crate::app::models::{ConfirmAction, Mode};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    /// The picker over `len` commits with commit `base` as the base.
    fn picker(len: usize, base: usize, name: &str) -> App {
        let mut app = app_with(linear(len), name);
        set_screen(100, 30);
        app.yes = false;
        app.select_commit_idx(base);
        press(&mut app, KeyCode::Char('C'));
        assert!(matches!(app.mode(), Mode::Squash));
        app
    }

    fn status(app: &App) -> &str {
        app.status_message.as_deref().unwrap_or("")
    }

    fn marked(app: &App) -> Vec<usize> {
        let mut marked: Vec<usize> = app
            .squash
            .as_ref()
            .unwrap()
            .squash_set
            .iter()
            .copied()
            .collect();
        marked.sort_unstable();
        marked
    }

    #[test]
    fn move_keys_walk_the_list_in_the_picker() {
        let mut app = picker(40, 5, "squash-keys");
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Down);
        assert_eq!(app.list_state.selected(), Some(7));
        press(&mut app, KeyCode::Char('k'));
        press(&mut app, KeyCode::Up);
        assert_eq!(app.list_state.selected(), Some(5));
        for (top, bottom) in [
            (KeyCode::Char('g'), KeyCode::Char('G')),
            (KeyCode::Home, KeyCode::End),
        ] {
            press(&mut app, bottom);
            assert_eq!(app.list_state.selected(), Some(39), "{bottom:?}");
            press(&mut app, KeyCode::Down);
            assert_eq!(app.list_state.selected(), Some(39), "stops at the end");
            press(&mut app, top);
            assert_eq!(app.list_state.selected(), Some(0), "{top:?}");
        }
        press(&mut app, KeyCode::PageDown);
        assert_eq!(app.list_state.selected(), Some(17), "a page of the list");
        assert_eq!(app.squash.as_ref().unwrap().base_idx, 5, "the base stays");
        assert!(marked(&app).is_empty(), "moving marks nothing");
        assert!(app.selected_stats_due_at.is_some(), "details follow the cursor");
    }

    #[test]
    fn space_marks_and_unmarks_and_the_status_counts() {
        let mut app = picker(6, 1, "squash-mark");
        press_all(&mut app, &[KeyCode::Down, KeyCode::Char(' ')]);
        assert_eq!(marked(&app), [2]);
        assert_eq!(status(&app), "Base: hash1  │  1 commit selected for squash");
        press_all(&mut app, &[KeyCode::Down, KeyCode::Char(' ')]);
        assert_eq!(marked(&app), [2, 3]);
        assert_eq!(status(&app), "Base: hash1  │  2 commits selected for squash");
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(marked(&app), [2], "Space again takes the mark off");
        assert_eq!(status(&app), "Base: hash1  │  1 commit selected for squash");
        assert_eq!(app.list_state.selected(), Some(3), "Space does not move");
    }

    #[test]
    fn base_commit_cannot_be_marked() {
        let mut app = picker(6, 1, "squash-mark-base");
        press(&mut app, KeyCode::Char(' '));
        assert!(marked(&app).is_empty());
        assert_eq!(status(&app), "Cannot mark the base commit for squash.");
    }

    /// Only commits can be marked: not the "Uncommitted changes" row, not
    /// the "… hidden" row of a collapsed branch.
    #[test]
    fn rows_that_are_no_commit_cannot_be_marked() {
        let mut app = app_with(merge_chain(), "squash-mark-rows");
        app.set_working_tree(dirty_files());
        app.select_commit_idx(1);
        press(&mut app, KeyCode::Char(' ')); // collapse the merge
        app.select_commit_idx(0);
        press(&mut app, KeyCode::Char('C'));
        let before = app.status_message.clone();
        app.list_state.select(Some(0));
        assert!(app.working_tree_selected());
        press(&mut app, KeyCode::Char(' '));
        app.list_state.select(Some(3));
        assert_eq!(app.selected_commit_index(), None, "the hidden row");
        press(&mut app, KeyCode::Char(' '));
        assert!(marked(&app).is_empty());
        assert_eq!(app.status_message, before);
        assert!(matches!(app.mode(), Mode::Squash));
    }

    #[test]
    fn enter_without_a_marked_commit_says_what_to_do() {
        let mut app = picker(4, 0, "squash-enter-empty");
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::Squash));
        assert_eq!(status(&app), "Select commits to squash with Space first.");
        assert!(app.squash_msg.is_none());
    }

    /// The editor starts with the message of the base and, under a comment
    /// line each, the messages of the marked commits, in list order.
    #[test]
    fn enter_opens_the_message_editor_with_all_messages() {
        let mut app = picker(6, 1, "squash-enter");
        // Marked out of order: 4 first, then 2.
        app.select_commit_idx(4);
        press(&mut app, KeyCode::Char(' '));
        app.select_commit_idx(2);
        press_all(&mut app, &[KeyCode::Char(' '), KeyCode::Enter]);
        assert!(matches!(app.mode(), Mode::SquashMessage));
        let state = app.squash_msg.as_ref().unwrap();
        assert_eq!(
            state.editor.lines,
            vec![
                "subject-1",
                "# --- hash2 ---",
                "subject-2",
                "# --- hash4 ---",
                "subject-4",
            ]
        );
        assert_eq!(state.base_hash, "hash1");
        assert_eq!(state.squash_hashes, vec!["hash2", "hash4"]);
        assert_eq!(
            state.combined_message(),
            "subject-1\nsubject-2\nsubject-4",
            "comment lines are not part of the message"
        );
        assert!(!state.editor.insert_mode, "opens in view mode");
        assert!(app.editor_save_selected, "Save is the selected button");
        assert!(!app.squash_message_has_changes());
    }

    /// Save asks before history is rewritten; No goes back to the picker
    /// with the cursor on the base and the marks kept.
    #[test]
    fn saving_the_message_asks_and_no_returns_to_the_picker() {
        let mut app = picker(6, 1, "squash-confirm");
        press_all(
            &mut app,
            &[
                KeyCode::Down,
                KeyCode::Down,
                KeyCode::Char(' '),
                KeyCode::Enter,
                KeyCode::Enter,
            ],
        );
        match app.mode() {
            Mode::Confirm(
                ConfirmAction::Squash {
                    base_hash,
                    squash_hashes,
                    message,
                },
                _,
            ) => {
                assert_eq!(base_hash, "hash1");
                assert_eq!(squash_hashes, &vec!["hash3".to_string()]);
                assert_eq!(message, "subject-1\nsubject-3");
            }
            other => panic!("no question: {other:?}"),
        }
        let Mode::Confirm(action, _) = app.mode().clone() else {
            unreachable!()
        };
        assert!(action.is_dangerous());
        assert_eq!(
            action.prompt_lines(),
            vec![
                "Squash 1 commit into base?",
                "Message: \"subject-1\"",
                "This rewrites commit history. U can undo it.",
            ]
        );
        press(&mut app, KeyCode::Char('n'));
        assert!(matches!(app.mode(), Mode::Squash));
        assert_eq!(app.selected_commit_index(), Some(1), "on the base");
        assert_eq!(marked(&app), [3]);
        assert_eq!(app.commits.len(), 6, "nothing was rewritten");
    }

    /// An empty message is not a message.
    #[test]
    fn squash_message_cannot_be_empty() {
        let mut app = picker(4, 0, "squash-empty-message");
        press_all(
            &mut app,
            &[KeyCode::Down, KeyCode::Char(' '), KeyCode::Enter],
        );
        let state = app.squash_msg.as_mut().unwrap();
        state.editor = crate::app::editor::MultilineEditor::from_lines(vec![
            "# only a comment".into(),
            "   ".into(),
        ]);
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::SquashMessage));
        assert_eq!(status(&app), "Message cannot be empty.");
    }

    /// Esc in the editor: back to the picker when nothing was typed, a
    /// question when the message changed.
    #[test]
    fn leaving_the_message_editor_asks_only_when_the_text_changed() {
        let mut app = picker(4, 0, "squash-editor-esc");
        press_all(
            &mut app,
            &[KeyCode::Down, KeyCode::Char(' '), KeyCode::Enter, KeyCode::Esc],
        );
        assert!(matches!(app.mode(), Mode::Squash));
        assert!(app.squash_msg.is_none());
        assert_eq!(app.selected_commit_index(), Some(0));
        assert_eq!(marked(&app), [1]);

        press_all(
            &mut app,
            &[
                KeyCode::Enter,
                KeyCode::Char('i'),
                KeyCode::Char('x'),
                KeyCode::Esc,
                KeyCode::Esc,
            ],
        );
        assert!(matches!(
            app.mode(),
            Mode::Confirm(ConfirmAction::DiscardSquashMessageEditor, false)
        ));
        press(&mut app, KeyCode::Char('n'));
        assert!(matches!(app.mode(), Mode::SquashMessage), "keeps editing");
        press_all(&mut app, &[KeyCode::Esc, KeyCode::Char('y')]);
        assert!(matches!(app.mode(), Mode::Squash));
        assert!(app.squash_msg.is_none());
    }

    #[test]
    fn esc_leaves_the_picker_with_the_cursor_on_the_base() {
        let mut app = picker(6, 2, "squash-esc");
        press_all(
            &mut app,
            &[KeyCode::Down, KeyCode::Char(' '), KeyCode::Char('G')],
        );
        assert!(!press(&mut app, KeyCode::Esc));
        assert!(matches!(app.mode(), Mode::Normal));
        assert!(app.squash.is_none());
        assert_eq!(app.selected_commit_index(), Some(2));
        assert_eq!(app.status_message, None);
        assert_eq!(app.commits.len(), 6);
    }

    #[test]
    fn q_and_ctrl_c_quit_from_the_picker() {
        let mut app = picker(4, 0, "squash-quit");
        assert!(press(&mut app, KeyCode::Char('q')));
        assert!(app.process_key(KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL
        )));
    }

    /// The keys of the commit list that start something else do nothing in
    /// the picker.
    #[test]
    fn other_keys_of_the_list_do_nothing_in_the_picker() {
        let mut app = picker(6, 2, "squash-other-keys");
        for code in ['e', 'C', 'E', 'm', '/', '.', 'O', 'r', 'l', 'b', 's', '2'] {
            assert!(!press(&mut app, KeyCode::Char(code)), "{code:?}");
            assert!(matches!(app.mode(), Mode::Squash), "{code:?}");
        }
        assert!(!app.history_loading && app.context_menu.is_none());
        assert_eq!(app.squash.as_ref().unwrap().base_idx, 2);
        assert_eq!(app.selected_commit_index(), Some(2));
    }
}

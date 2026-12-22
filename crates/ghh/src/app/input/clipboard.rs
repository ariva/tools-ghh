//! Clipboard integration and paste routing. Uses `arboard` first and falls
//! back to the common CLI tools (pbcopy/pbpaste, wl-clipboard, xclip, xsel).
//! The tests get a clipboard of their own (`system`, the test half).

use crate::app::App;
use crate::app::models::Mode;
use arboard::Clipboard;

/// The clipboard of the machine.
#[cfg(not(test))]
mod system {
    use arboard::Clipboard;
    use std::io::Write;
    use std::process::{Command, Stdio};

    /// `None` when the clipboard cannot be opened (no display).
    pub(super) fn open() -> Option<Clipboard> {
        Clipboard::new().ok()
    }

    pub(super) fn read() -> Option<String> {
        if let Ok(mut clipboard) = Clipboard::new()
            && let Ok(text) = clipboard.get_text()
            && !text.is_empty()
        {
            return Some(text);
        }

        let commands: [(&str, &[&str]); 4] = [
            ("pbpaste", &[]),
            ("wl-paste", &["-n"]),
            ("xclip", &["-selection", "clipboard", "-o"]),
            ("xsel", &["--clipboard", "--output"]),
        ];

        for (program, args) in commands {
            let output = match Command::new(program).args(args).output() {
                Ok(output) => output,
                Err(_) => continue,
            };
            if output.status.success() {
                let text = String::from_utf8_lossy(&output.stdout).into_owned();
                return Some(text);
            }
        }
        None
    }

    /// `handle` is kept open for the next copy.
    pub(super) fn write(handle: &mut Option<Clipboard>, text: &str) -> bool {
        if handle.is_none() {
            *handle = open();
        }
        if let Some(clipboard) = handle.as_mut()
            && clipboard.set_text(text).is_ok()
        {
            return true;
        }

        let commands: [(&str, &[&str]); 4] = [
            ("pbcopy", &[]),
            ("wl-copy", &[]),
            ("xclip", &["-selection", "clipboard"]),
            ("xsel", &["--clipboard", "--input"]),
        ];
        for (program, args) in commands {
            let Ok(mut child) = Command::new(program)
                .args(args)
                .stdin(Stdio::piped())
                .spawn()
            else {
                continue;
            };
            if child
                .stdin
                .as_mut()
                .is_some_and(|stdin| stdin.write_all(text.as_bytes()).is_ok())
                && child.wait().is_ok_and(|status| status.success())
            {
                return true;
            }
        }
        false
    }
}

/// What the tests have in place of the clipboard of the machine: a text
/// per thread, so per test. The real one is shared by every test that
/// runs at the same moment, and it is the user's: a test run must not
/// overwrite what they copied. On macOS it also ended the test run now
/// and then (AppKit, used from many threads at once, crashes).
#[cfg(test)]
mod system {
    use arboard::Clipboard;
    use std::cell::RefCell;

    thread_local! {
        static TEXT: RefCell<Option<String>> = const { RefCell::new(None) };
    }

    pub(super) fn open() -> Option<Clipboard> {
        None
    }

    pub(super) fn read() -> Option<String> {
        TEXT.with(|text| text.borrow().clone())
    }

    pub(super) fn write(_handle: &mut Option<Clipboard>, text: &str) -> bool {
        TEXT.with(|kept| *kept.borrow_mut() = Some(text.to_string()));
        true
    }
}

/// The clipboard handle an `App` starts with.
pub(crate) fn open_clipboard() -> Option<Clipboard> {
    system::open()
}

impl App {
    /// Puts pasted text into the text field of the current mode. Does
    /// nothing where no text is typed.
    pub fn handle_paste(&mut self, text: String) {
        if self.shell_has_input() {
            return self.paste_shell(&text);
        }
        if self.debug_log_typing() {
            return self.paste_debug_log(&text);
        }
        if self.can_paste_here() {
            self.event_bus.typed(text.chars().count(), self.current_screen());
        }
        if self.help_typing() {
            return self.paste_help_search(&text);
        }
        if self.go_typing() {
            return self.paste_go(&text);
        }
        if self.diff_find_typing() {
            return self.paste_diff_find(&text);
        }
        if self.file_find_typing() {
            return self.paste_file_find(&text);
        }
        match self.mode() {
            Mode::Search => self.paste_search_text(&text),
            Mode::Edit => self.paste_edit_text(&text),
            Mode::EditCommitMessage => self.paste_commit_message_editor(&text),
            Mode::EditCommitField | Mode::EditConflict => self.paste_commit_field_editor(&text),
            Mode::SquashMessage => self.paste_squash_message_editor(&text),
            Mode::RefChoice => {
                if let Some(choice) = self.ref_choice.as_mut()
                    && let Some((_, name)) = choice.input.as_mut()
                {
                    // What is selected is replaced.
                    crate::app::editor::line::cut_selection(name, &mut choice.cursor, &mut self.input_anchor);
                    crate::app::editor::line::insert_text(name, &mut choice.cursor, &text);
                    choice.error = None;
                }
                self.refresh_path_offer();
            }
            // The filter of the commits pane, in the views that have one.
            Mode::Refs | Mode::Repos | Mode::Compare
                if self.side_refs().is_some_and(|refs| refs.side.commit_filter_input) =>
            {
                if let Some(refs) = self.side_refs_mut() {
                    let side = &mut refs.side;
                    crate::app::editor::line::insert_text(
                        &mut side.commit_filter,
                        &mut side.commit_filter_cursor,
                        &text,
                    );
                    side.selected = 0;
                }
            }
            Mode::Repos => {
                if let Some(view) = self.repos.as_mut().filter(|view| view.filter_input) {
                    crate::app::editor::line::insert_text(&mut view.filter, &mut view.filter_cursor, &text);
                    view.refresh_rows();
                }
            }
            Mode::Reflog => {
                if let Some(view) = self.reflog.as_mut().filter(|view| view.filter_input) {
                    crate::app::editor::line::insert_text(&mut view.filter, &mut view.filter_cursor, &text);
                    view.refresh_rows();
                }
            }
            Mode::Refs => {
                if let Some(refs) = self.refs.as_mut().filter(|refs| refs.filter_input) {
                    crate::app::editor::line::insert_text(
                        &mut refs.filter,
                        &mut refs.filter_cursor,
                        &text,
                    );
                    refs.rebuild_rows();
                }
            }
            _ => {}
        }
    }

    /// Whether the current mode has a text field a paste can go into.
    /// Asked before the clipboard is read, so Ctrl+V elsewhere costs nothing
    /// and says nothing.
    pub fn can_paste_here(&self) -> bool {
        if self.help_typing() || self.go_typing() || self.diff_find_typing() || self.file_find_typing() {
            return true;
        }
        match self.mode() {
            Mode::Search => true,
            Mode::Edit => self
                .edit
                .as_ref()
                .map(|edit| edit.field != crate::app::EditField::Message)
                .unwrap_or(false),
            Mode::EditCommitMessage | Mode::EditCommitField | Mode::EditConflict => self.commit_msg_editor.is_some(),
            Mode::SquashMessage => self.squash_msg.is_some(),
            Mode::RefChoice => (self.ref_choice.as_ref()).is_some_and(|choice| choice.input.is_some()),
            Mode::Refs => self.refs_filter_input(),
            Mode::Repos => self.repos_typing(),
            Mode::Reflog => self.reflog_typing(),
            Mode::Compare => self.compare_typing(),
            Mode::Debugger => self.debug_log_typing(),
            _ => false,
        }
    }

    /// Ctrl+V: reads the clipboard and pastes it; an empty or unreadable
    /// clipboard leaves a status message instead.
    pub fn paste_from_clipboard(&mut self) {
        match Self::read_clipboard_text() {
            Some(text) if !text.is_empty() => self.handle_paste(text),
            _ => self.status_message = Some("Clipboard paste unavailable.".into()),
        }
    }

    /// The clipboard text: `arboard` first, then the first CLI tool that
    /// runs successfully. `None` when nothing could be read.
    pub(crate) fn read_clipboard_text() -> Option<String> {
        system::read()
    }

    /// Copies `text` to the clipboard: `arboard` first (the handle is kept
    /// in `self.clipboard` for the next copy), then the CLI tools.
    /// Returns `false` when every way failed.
    pub(crate) fn write_clipboard_text(&mut self, text: &str) -> bool {
        system::write(&mut self.clipboard, text)
    }
}

#[cfg(test)]
mod tests {
    use crate::app::features::commit_list::testing::{app_with, linear, press, press_all};
    use crate::app::models::Mode;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    /// A paste has a place to go only where text is typed.
    #[test]
    fn paste_is_taken_only_where_text_is_typed() {
        let mut app = app_with(linear(3), "paste-where");
        app.list_state.select(Some(0));
        assert!(!app.can_paste_here(), "the commit list");
        app.handle_paste("ignored".into());
        assert!(matches!(app.mode(), Mode::Normal));

        press(&mut app, KeyCode::Char('C'));
        assert!(!app.can_paste_here(), "the squash picker");
        press(&mut app, KeyCode::Esc);
        app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);
        assert!(!app.can_paste_here(), "the debugger");
        app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);

        press(&mut app, KeyCode::Char('/'));
        assert!(app.can_paste_here(), "the search popup");
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char('B'));
        assert!(app.can_paste_here(), "the name of a new branch");
    }

    /// Pasted into a search field at the cursor, line breaks as blanks.
    #[test]
    fn paste_into_the_search_goes_in_at_the_cursor_on_one_line() {
        let mut app = app_with(linear(3), "paste-search");
        press_all(
            &mut app,
            &[
                KeyCode::Char('/'),
                KeyCode::Char('a'),
                KeyCode::Char('z'),
                KeyCode::Left,
            ],
        );
        app.handle_paste("one\ntwo".into());
        assert_eq!(app.search.value(app.search.field), "aone twoz");
        assert_eq!(app.search.cursor, 8, "behind what was pasted");
    }

    /// The name popup of a new branch takes the paste at the cursor.
    #[test]
    fn paste_into_a_name_popup_goes_into_the_name() {
        let mut app = app_with(linear(3), "paste-name");
        app.list_state.select(Some(0));
        press_all(&mut app, &[KeyCode::Char('B'), KeyCode::Char('x')]);
        app.handle_paste("feature/".into());
        let choice = app.ref_choice.as_ref().unwrap();
        assert_eq!(choice.input.as_ref().unwrap().1, "xfeature/");
    }

    /// The squash message: a paste switches the editor to edit mode and
    /// keeps its line breaks.
    #[test]
    fn paste_into_the_squash_message_keeps_the_lines() {
        let mut app = app_with(linear(3), "paste-squash");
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
        assert!(app.can_paste_here());
        let before = app.squash_msg.as_ref().unwrap().editor.lines.len();
        app.handle_paste("first\nsecond".into());
        let editor = &app.squash_msg.as_ref().unwrap().editor;
        assert!(editor.insert_mode);
        assert_eq!(editor.lines.len(), before + 1);
        assert!(editor.lines.join("\n").contains("first\nsecond"));
    }

    /// What is copied in a test stays in the test: it is read back there,
    /// and another test (another thread) does not see it.
    #[test]
    fn tests_copy_and_paste_through_a_clipboard_of_their_own() {
        let mut app = app_with(linear(3), "paste-own-clipboard");
        assert!(app.clipboard.is_none(), "the clipboard of the machine is not opened");
        assert_eq!(crate::app::App::read_clipboard_text(), None, "empty at the start");
        assert!(app.write_clipboard_text("kept here"));
        assert!(app.clipboard.is_none());
        let elsewhere = std::thread::spawn(crate::app::App::read_clipboard_text).join().unwrap();
        assert_eq!(elsewhere, None);

        press(&mut app, KeyCode::Char('/'));
        app.paste_from_clipboard();
        assert_eq!(app.search.value(app.search.field), "kept here");
    }

    /// Ctrl+V in the commit list is no paste: there is nowhere to paste
    /// to, the clipboard is not read and nothing is said about it.
    #[test]
    fn ctrl_v_pastes_nothing_in_the_commit_list() {
        let mut app = app_with(linear(3), "paste-ctrl-v");
        app.list_state.select(Some(0));
        app.process_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL));
        assert_eq!(app.status_message, None, "no \"Clipboard paste unavailable.\"");
        assert!(matches!(app.mode(), Mode::Normal));
    }

    /// Nor is it a plain `v`: the diff pane stays as it is.
    #[test]
    fn ctrl_v_does_not_toggle_the_diff_pane() {
        let mut app = app_with(linear(3), "paste-ctrl-v-pane");
        app.list_state.select(Some(0));
        let shown = app.show_commit_diff;
        app.process_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL));
        assert_eq!(app.show_commit_diff, shown);
        app.process_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));
        assert_ne!(app.show_commit_diff, shown, "v alone still does");
    }
}

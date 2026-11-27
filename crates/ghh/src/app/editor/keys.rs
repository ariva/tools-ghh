//! The keys of every [`MultilineEditor`] popup: the squash message, the
//! commit message of staging and the message field of Edit Commit. The
//! bindings are written once, here; each popup only decides what the keys
//! that leave the editor do (submit, escape, quit, button focus), which
//! come back as an [`EditorKeyOutcome`].
//!
//! Editors open in insert mode: Enter adds a line, Ctrl+Shift+Enter runs
//! the selected button (Ctrl+S too, for terminals that cannot tell it from
//! Enter). Esc goes to the view-only command mode, where Enter runs the
//! button.

use crate::app::editor::MultilineEditor;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// What a key press means beyond pure text editing. `Handled` covers every
/// key the editor consumed itself (cursor moves, typing, `dd`, …).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorKeyOutcome {
    /// The editor consumed the key; nothing else to do.
    Handled,
    /// Ctrl+C — the app should quit.
    Quit,
    /// Esc in command mode — the caller decides between discarding and
    /// asking for confirmation when there are unsaved changes.
    Escape,
    /// Execute the selected button: Ctrl+Shift+Enter or Ctrl+S in insert mode,
    /// Enter or Ctrl+S in command mode.
    Submit,
    /// Tab/BackTab in either mode — the caller moves the Save/Cancel focus.
    SwitchButton,
}

/// Apply one key press to `editor`, using the shared vim-like binding set.
pub fn handle_editor_key(editor: &mut MultilineEditor, key: KeyEvent) -> EditorKeyOutcome {
    if editor.insert_mode {
        handle_insert_mode(editor, key)
    } else {
        handle_command_mode(editor, key)
    }
}

/// Insert mode: keys type. Only Esc (to command mode), the submit keys
/// and Tab do something else. Ctrl+C is not looked at here.
fn handle_insert_mode(editor: &mut MultilineEditor, key: KeyEvent) -> EditorKeyOutcome {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        KeyCode::Esc => editor.exit_insert_mode(),
        // Seen as Ctrl+Shift+Enter only where the terminal reports it (kitty
        // keyboard protocol, turned on in main.rs); elsewhere it arrives as
        // a plain Enter and adds a line, and Ctrl+S is the way to submit.
        KeyCode::Enter
            if key
                .modifiers
                .contains(KeyModifiers::CONTROL | KeyModifiers::SHIFT) =>
        {
            return EditorKeyOutcome::Submit;
        }
        KeyCode::Char('s') if ctrl => return EditorKeyOutcome::Submit,
        KeyCode::Tab | KeyCode::BackTab => return EditorKeyOutcome::SwitchButton,
        // Only plain and shifted characters are text; one typed with Ctrl
        // or Alt is dropped, not inserted.
        KeyCode::Char(c)
            if key.modifiers == KeyModifiers::NONE || key.modifiers == KeyModifiers::SHIFT =>
        {
            editor.insert_char(c);
        }
        KeyCode::Backspace => editor.backspace(),
        KeyCode::Delete => editor.delete_at(),
        KeyCode::Enter => editor.split_line(),
        KeyCode::Left => editor.move_left(),
        KeyCode::Right => editor.move_right(),
        KeyCode::Up => editor.move_up(),
        KeyCode::Down => editor.move_down(),
        KeyCode::Home if ctrl => editor.move_doc_start(),
        KeyCode::End if ctrl => editor.move_doc_end(),
        KeyCode::Home => editor.move_line_start(),
        KeyCode::End => editor.move_line_end(),
        _ => {}
    }
    EditorKeyOutcome::Handled
}

/// Command (view) mode: letters are commands, nothing is typed. The arms
/// with a modifier come first, so Alt+j moves the line and plain j the
/// cursor.
fn handle_command_mode(editor: &mut MultilineEditor, key: KeyEvent) -> EditorKeyOutcome {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    // Any key other than the second one of `dd`, `cc` or `yy` cancels the
    // pending first; cleared up front and set again in those arms below.
    let pending = editor.pending.take();

    match key.code {
        // Alt+Down / Alt+Up, or Alt+j / Alt+k where the terminal keeps the
        // arrows: the line moves, the cursor with it.
        KeyCode::Down | KeyCode::Char('j') if alt => editor.move_line(true),
        KeyCode::Up | KeyCode::Char('k') if alt => editor.move_line(false),
        KeyCode::Char('c') if ctrl => return EditorKeyOutcome::Quit,
        KeyCode::Char('s') if ctrl => return EditorKeyOutcome::Submit,
        KeyCode::Enter => return EditorKeyOutcome::Submit,
        KeyCode::Esc => return EditorKeyOutcome::Escape,
        KeyCode::Tab | KeyCode::BackTab => return EditorKeyOutcome::SwitchButton,
        KeyCode::Char('j') | KeyCode::Down => editor.move_down(),
        KeyCode::Char('k') | KeyCode::Up => editor.move_up(),
        KeyCode::Char('h') | KeyCode::Left => editor.move_left(),
        KeyCode::Char('l') | KeyCode::Right => {
            // In command mode the cursor stops on the last character, not after it.
            let max = editor.line_len().saturating_sub(1);
            if editor.cursor_col < max {
                editor.cursor_col += 1;
            }
        }
        KeyCode::Char('i') => editor.insert_mode = true,
        KeyCode::Char('a') => {
            editor.cursor_col = (editor.cursor_col + 1).min(editor.line_len());
            editor.insert_mode = true;
        }
        KeyCode::Char('A') => {
            editor.cursor_col = editor.line_len();
            editor.insert_mode = true;
        }
        KeyCode::Char('o') => editor.open_line_below(),
        KeyCode::Char('O') => editor.open_line_above(),
        // cc and dd cut the line (it is kept for p / P), yy copies it.
        KeyCode::Char(first @ ('d' | 'c' | 'y')) => {
            if pending != Some(first) {
                editor.pending = Some(first);
            } else if first == 'y' {
                editor.yank_line();
            } else {
                editor.cut_line();
            }
        }
        KeyCode::Char('p') => editor.paste_line(false),
        KeyCode::Char('P') => editor.paste_line(true),
        KeyCode::Char('x') | KeyCode::Delete => editor.delete_at(),
        KeyCode::Char('0') | KeyCode::Home => {
            if ctrl {
                editor.move_doc_start();
            } else {
                editor.move_line_start();
            }
        }
        KeyCode::Char('$') | KeyCode::End => {
            if ctrl {
                editor.move_doc_end();
            } else {
                // Onto the last character, as `l` stops there too.
                editor.cursor_col = editor.line_len().saturating_sub(1);
            }
        }
        _ => {}
    }
    EditorKeyOutcome::Handled
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    #[test]
    fn typing_in_insert_mode() {
        let mut editor = MultilineEditor::new("");
        editor.insert_mode = true;
        for c in "hi".chars() {
            assert_eq!(
                handle_editor_key(&mut editor, key(KeyCode::Char(c))),
                EditorKeyOutcome::Handled
            );
        }
        assert_eq!(editor.text(), "hi");
    }

    /// The first Esc only leaves insert mode; the caller hears of the
    /// second one.
    #[test]
    fn esc_leaves_insert_mode_then_reports_escape() {
        let mut editor = MultilineEditor::new("abc");
        editor.insert_mode = true;
        assert_eq!(
            handle_editor_key(&mut editor, key(KeyCode::Esc)),
            EditorKeyOutcome::Handled
        );
        assert!(!editor.insert_mode);
        assert_eq!(
            handle_editor_key(&mut editor, key(KeyCode::Esc)),
            EditorKeyOutcome::Escape
        );
    }

    #[test]
    fn dd_deletes_line_single_d_does_not() {
        let mut editor = MultilineEditor::new("one\ntwo");
        handle_editor_key(&mut editor, key(KeyCode::Char('d')));
        assert_eq!(editor.lines.len(), 2);
        handle_editor_key(&mut editor, key(KeyCode::Char('d')));
        assert_eq!(editor.lines, vec!["two".to_string()]);
    }

    /// cc cuts a line and p / P put it back elsewhere; yy copies; Alt+arrows
    /// (or Alt+j / Alt+k) move a line; none of it in insert mode.
    #[test]
    fn cut_paste_copy_and_move_lines() {
        let alt = |code| KeyEvent::new(code, KeyModifiers::ALT);
        let press = |editor: &mut MultilineEditor, keys: &str| {
            for c in keys.chars() {
                assert_eq!(
                    handle_editor_key(editor, key(KeyCode::Char(c))),
                    EditorKeyOutcome::Handled
                );
            }
        };
        let mut editor = MultilineEditor::new("one\ntwo\nthree");
        // cc on the first line, p under what is now the second.
        press(&mut editor, "cc");
        assert_eq!(editor.lines, ["two", "three"]);
        assert_eq!(editor.register.as_deref(), Some("one"));
        assert!(!editor.insert_mode, "cut, not vim's change: still view mode");
        press(&mut editor, "jp");
        assert_eq!(editor.lines, ["two", "three", "one"]);
        assert_eq!((editor.cursor_line, editor.cursor_col), (2, 0), "on the pasted line");
        // P above; the kept line can be pasted again.
        press(&mut editor, "kkP");
        assert_eq!(editor.lines, ["one", "two", "three", "one"]);
        // dd keeps what it removes as well, and replaces what was kept.
        editor.cursor_line = 3;
        press(&mut editor, "dd");
        assert_eq!(editor.lines, ["one", "two", "three"]);
        assert_eq!(editor.register.as_deref(), Some("one"));
        // yy copies without removing.
        editor.cursor_line = 1;
        press(&mut editor, "yyp");
        assert_eq!(editor.lines, ["one", "two", "two", "three"]);
        // A single c, d or y does nothing, and another key cancels it.
        press(&mut editor, "cjc");
        press(&mut editor, "dyd");
        assert_eq!(editor.lines.len(), 4);
        assert_eq!(editor.pending, Some('d'));
        press(&mut editor, "l");
        assert_eq!(editor.pending, None);

        // Moving: down, down, stop at the end; up with Alt+k; stop at the top.
        let mut editor = MultilineEditor::new("a\nbb\nccc");
        handle_editor_key(&mut editor, alt(KeyCode::Down));
        assert_eq!((editor.lines.clone(), editor.cursor_line), (vec!["bb".into(), "a".into(), "ccc".to_string()], 1));
        handle_editor_key(&mut editor, alt(KeyCode::Char('j')));
        handle_editor_key(&mut editor, alt(KeyCode::Down));
        assert_eq!((editor.lines.clone(), editor.cursor_line), (vec!["bb".into(), "ccc".into(), "a".to_string()], 2));
        handle_editor_key(&mut editor, alt(KeyCode::Char('k')));
        handle_editor_key(&mut editor, alt(KeyCode::Up));
        handle_editor_key(&mut editor, alt(KeyCode::Up));
        assert_eq!((editor.lines.clone(), editor.cursor_line), (vec!["a".into(), "bb".into(), "ccc".to_string()], 0));
        // Plain j / k still move the cursor, not the line.
        press(&mut editor, "j");
        assert_eq!((editor.lines[0].as_str(), editor.cursor_line), ("a", 1));

        // The only line: cut leaves an empty one and keeps the text;
        // paste with nothing kept does nothing.
        let mut editor = MultilineEditor::new("only");
        press(&mut editor, "p");
        assert_eq!(editor.lines, ["only"]);
        press(&mut editor, "cc");
        assert_eq!((editor.lines.clone(), editor.register.clone()), (vec![String::new()], Some("only".into())));
        press(&mut editor, "P");
        assert_eq!(editor.lines, ["only", ""]);

        // Insert mode: the letters are text, Alt+arrows move no line.
        let mut editor = MultilineEditor::new("x\ny");
        editor.insert_mode = true;
        editor.cursor_col = 1;
        press(&mut editor, "ccp");
        handle_editor_key(&mut editor, alt(KeyCode::Down));
        assert_eq!(editor.lines, ["xccp", "y"]);
        assert_eq!(editor.register, None);
    }

    #[test]
    fn pending_d_is_cancelled_by_other_keys() {
        let mut editor = MultilineEditor::new("one\ntwo");
        handle_editor_key(&mut editor, key(KeyCode::Char('d')));
        handle_editor_key(&mut editor, key(KeyCode::Char('j')));
        handle_editor_key(&mut editor, key(KeyCode::Char('d')));
        assert_eq!(editor.lines.len(), 2, "j must cancel the pending d");
    }

    /// The keys of command mode that the caller acts on: Enter and Ctrl+S
    /// submit, Ctrl+C quits, Tab switches the button.
    #[test]
    fn command_mode_exit_keys() {
        let mut editor = MultilineEditor::new("x");
        assert_eq!(
            handle_editor_key(&mut editor, key(KeyCode::Enter)),
            EditorKeyOutcome::Submit
        );
        assert_eq!(
            handle_editor_key(&mut editor, ctrl('s')),
            EditorKeyOutcome::Submit
        );
        assert_eq!(
            handle_editor_key(&mut editor, ctrl('c')),
            EditorKeyOutcome::Quit
        );
        assert_eq!(
            handle_editor_key(&mut editor, key(KeyCode::Tab)),
            EditorKeyOutcome::SwitchButton
        );
    }

    /// Enter and Shift+Enter add a line; Ctrl+Shift+Enter and Ctrl+S
    /// submit and leave the text and the mode as they are.
    #[test]
    fn insert_mode_enter_adds_a_line_and_ctrl_shift_enter_submits() {
        let mut editor = MultilineEditor::new("ab");
        editor.insert_mode = true;
        assert_eq!(
            handle_editor_key(&mut editor, key(KeyCode::Enter)),
            EditorKeyOutcome::Handled
        );
        assert_eq!(editor.lines.len(), 2, "Enter adds a line");
        // Shift alone is not the execute key: it adds a line like Enter.
        assert_eq!(
            handle_editor_key(
                &mut editor,
                KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT)
            ),
            EditorKeyOutcome::Handled
        );
        assert_eq!(editor.lines.len(), 3);
        assert_eq!(
            handle_editor_key(
                &mut editor,
                KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL | KeyModifiers::SHIFT)
            ),
            EditorKeyOutcome::Submit
        );
        assert_eq!(
            handle_editor_key(&mut editor, ctrl('s')),
            EditorKeyOutcome::Submit
        );
        assert_eq!(editor.lines.len(), 3, "submitting adds nothing");
        assert!(editor.insert_mode);
    }

    #[test]
    fn insert_mode_tab_switches_the_button() {
        let mut editor = MultilineEditor::new("ab");
        editor.insert_mode = true;
        for code in [KeyCode::Tab, KeyCode::BackTab] {
            assert_eq!(
                handle_editor_key(&mut editor, key(code)),
                EditorKeyOutcome::SwitchButton
            );
        }
        assert_eq!(editor.text(), "ab", "Tab types nothing");
    }

    /// `o` adds an empty line under the cursor's and types there.
    #[test]
    fn open_line_below_enters_insert_mode() {
        let mut editor = MultilineEditor::new("top");
        handle_editor_key(&mut editor, key(KeyCode::Char('o')));
        assert!(editor.insert_mode);
        assert_eq!(editor.lines, vec!["top".to_string(), String::new()]);
        assert_eq!(editor.cursor_line, 1);
    }
}

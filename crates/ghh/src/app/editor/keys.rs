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
    // What changed the text since the last key (a paste, the mouse, an
    // earlier message) is an undo step of its own.
    editor.record(false);
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    match key.code {
        // Ctrl+Shift+Z is seen only where the terminal reports Shift with
        // it (kitty keyboard protocol); elsewhere it arrives as Ctrl+Z and
        // undoes, and Ctrl+Y is the way to redo.
        KeyCode::Char('Z') if ctrl => editor.redo(),
        KeyCode::Char('z') if ctrl && shift => editor.redo(),
        KeyCode::Char('y') if ctrl => editor.redo(),
        KeyCode::Char('z') if ctrl => editor.undo(),
        // Vim's own, in view mode.
        KeyCode::Char('r') if ctrl && !editor.insert_mode => editor.redo(),
        KeyCode::Char('u') if key.modifiers.is_empty() && !editor.insert_mode => editor.undo(),
        _ => {
            // A letter typed with nothing selected goes on with the run of
            // typing before it: one undo step for the word.
            let typed = editor.insert_mode
                && editor.anchor.is_none()
                && matches!(key.code, KeyCode::Char(c) if !c.is_whitespace())
                && (key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT);
            let outcome = if editor.insert_mode {
                handle_insert_mode(editor, key)
            } else {
                handle_command_mode(editor, key)
            };
            editor.record(typed);
            return outcome;
        }
    }
    EditorKeyOutcome::Handled
}

/// Ctrl+C: the selection for the clipboard, or the whole text when
/// nothing is selected.
fn copy(editor: &mut MultilineEditor) {
    editor.copied = Some(match editor.selected_text() {
        Some(text) => (text, false),
        None => (editor.text(), true),
    });
}

/// Insert mode: keys type. Esc (drops a selection, then to command
/// mode), the submit keys and Tab do something else; Shift with a move
/// selects, Ctrl+A is all of the text, Ctrl+C copies and Ctrl+X cuts.
fn handle_insert_mode(editor: &mut MultilineEditor, key: KeyEvent) -> EditorKeyOutcome {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let moving = matches!(
        key.code,
        KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down | KeyCode::Home | KeyCode::End
    );
    // Shift with a move grows the selection from where the cursor was;
    // a move without it drops the selection.
    if moving && key.modifiers.contains(KeyModifiers::SHIFT) {
        editor.anchor.get_or_insert((editor.cursor_line, editor.cursor_col));
    } else if moving {
        editor.anchor = None;
    }
    match key.code {
        KeyCode::Esc if editor.selection().is_some() => editor.anchor = None,
        KeyCode::Esc => {
            editor.anchor = None;
            editor.exit_insert_mode()
        }
        KeyCode::Char('a') if ctrl => editor.select_all(),
        KeyCode::Char('c') if ctrl => copy(editor),
        KeyCode::Char('x') if ctrl => {
            if let Some(text) = editor.delete_selection() {
                editor.copied = Some((text, false));
            }
        }
        KeyCode::Left if ctrl => editor.move_word(false),
        KeyCode::Right if ctrl => editor.move_word(true),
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
        KeyCode::Tab | KeyCode::BackTab => {
            editor.anchor = None;
            return EditorKeyOutcome::SwitchButton;
        }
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
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    let arrow = matches!(
        key.code,
        KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down | KeyCode::Home | KeyCode::End
    );
    let moving = !alt && (arrow || matches!(key.code, KeyCode::Char('h' | 'j' | 'k' | 'l' | '0' | '$')));

    // ── A selection (`v`, or Shift with an arrow): `y` copies it, `d` /
    // `x` cut it, Esc or `v` drop it, a move grows it. Any other key
    // drops it and does what it does.
    if editor.anchor.is_some() && !alt && !ctrl {
        match key.code {
            KeyCode::Esc | KeyCode::Char('v') => {
                editor.anchor = None;
                return EditorKeyOutcome::Handled;
            }
            KeyCode::Char('y') => {
                copy(editor);
                editor.anchor = None;
                return EditorKeyOutcome::Handled;
            }
            KeyCode::Char('d' | 'x') | KeyCode::Delete => {
                if let Some(text) = editor.delete_selection() {
                    editor.copied = Some((text, false));
                }
                editor.anchor = None;
                return EditorKeyOutcome::Handled;
            }
            _ => {}
        }
    }
    if arrow && shift {
        editor.anchor.get_or_insert((editor.cursor_line, editor.cursor_col));
    } else if !moving && !(ctrl && matches!(key.code, KeyCode::Char('a' | 'c'))) {
        editor.anchor = None;
    }

    match key.code {
        // Alt+Down / Alt+Up, or Alt+j / Alt+k where the terminal keeps the
        // arrows: the line moves, the cursor with it.
        KeyCode::Down | KeyCode::Char('j') if alt => editor.move_line(true),
        KeyCode::Up | KeyCode::Char('k') if alt => editor.move_line(false),
        // Never quits ghh here: a message would be lost to a habit.
        KeyCode::Char('c') if ctrl => copy(editor),
        KeyCode::Char('a') if ctrl => editor.select_all(),
        KeyCode::Char('v') => editor.anchor = Some((editor.cursor_line, editor.cursor_col)),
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
                editor.copied = editor.register.clone().map(|line| (line, false));
            } else {
                editor.cut_line();
                editor.copied = editor.register.clone().map(|line| (line, false));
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

    /// Ctrl+Z goes back a step and Ctrl+Shift+Z (or Ctrl+Y) forward: a
    /// run of letters is one step, a paste between two keys is one, and a
    /// new edit after an undo leaves nothing to redo.
    #[test]
    fn undo_and_redo_walk_the_edits() {
        let shifted = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL | KeyModifiers::SHIFT);
        let type_in = |editor: &mut MultilineEditor, text: &str| {
            for c in text.chars() {
                handle_editor_key(editor, key(KeyCode::Char(c)));
            }
        };
        let mut editor = MultilineEditor::new("");
        editor.insert_mode = true;
        type_in(&mut editor, "fix bug");
        editor.insert_text("\npasted");
        handle_editor_key(&mut editor, key(KeyCode::Backspace));
        assert_eq!(editor.lines, ["fix bug", "paste"]);

        let mut seen = Vec::new();
        for _ in 0..6 {
            handle_editor_key(&mut editor, ctrl('z'));
            seen.push(editor.lines.join("|"));
        }
        assert_eq!(seen, ["fix bug|pasted", "fix bug", "fix ", "fix", "", ""]);
        assert_eq!((editor.cursor_line, editor.cursor_col), (0, 0));

        handle_editor_key(&mut editor, shifted);
        handle_editor_key(&mut editor, ctrl('y'));
        assert_eq!(editor.lines, ["fix "]);
        assert_eq!(editor.cursor_col, 4, "the cursor comes back with the text");
        // A new edit: what was undone is gone.
        type_in(&mut editor, "typo");
        handle_editor_key(&mut editor, shifted);
        assert_eq!(editor.lines, ["fix typo"]);

        // View mode: u and Ctrl+R; in edit mode u is a letter.
        handle_editor_key(&mut editor, key(KeyCode::Esc));
        handle_editor_key(&mut editor, key(KeyCode::Char('u')));
        assert_eq!(editor.lines, ["fix "]);
        handle_editor_key(&mut editor, ctrl('r'));
        assert_eq!(editor.lines, ["fix typo"]);
        handle_editor_key(&mut editor, key(KeyCode::Char('d')));
        handle_editor_key(&mut editor, key(KeyCode::Char('d')));
        handle_editor_key(&mut editor, key(KeyCode::Char('u')));
        assert_eq!(editor.lines, ["fix typo"], "dd is undone");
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
        // Ctrl+C copies the whole text and never quits.
        assert_eq!(handle_editor_key(&mut editor, ctrl('c')), EditorKeyOutcome::Handled);
        assert_eq!(editor.copied.take().map(|(_, whole)| whole), Some(true));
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
    fn shift(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::SHIFT)
    }

    /// An editor in insert mode, the cursor at (line, col).
    fn typing(text: &str, line: usize, col: usize) -> MultilineEditor {
        let mut editor = MultilineEditor::new(text);
        editor.insert_mode = true;
        (editor.cursor_line, editor.cursor_col) = (line, col);
        editor
    }

    /// Insert mode: Shift with a move selects, forth and back and over
    /// lines; Ctrl+C hands the selection to the clipboard and keeps it;
    /// a move without Shift drops it; Esc drops it before it leaves the
    /// mode; with nothing selected Ctrl+C is the whole text.
    #[test]
    fn shift_selects_and_ctrl_c_copies() {
        let mut editor = typing("fix: rounding of totals\n\nTotals use Decimal.", 0, 5);
        for _ in 0..8 {
            handle_editor_key(&mut editor, shift(KeyCode::Right));
        }
        assert_eq!(editor.selected_text().as_deref(), Some("rounding"));
        handle_editor_key(&mut editor, ctrl('c'));
        assert_eq!(editor.copied.take(), Some(("rounding".to_string(), false)));
        assert!(editor.selection().is_some(), "copied: still selected");
        // Back over the start: the selection turns around its anchor.
        for _ in 0..10 {
            handle_editor_key(&mut editor, shift(KeyCode::Left));
        }
        assert_eq!(editor.selected_text().as_deref(), Some(": "));
        // Over lines, the empty one included.
        handle_editor_key(&mut editor, key(KeyCode::End));
        assert_eq!(editor.selection(), None, "a move without Shift drops it");
        handle_editor_key(&mut editor, shift(KeyCode::Down));
        handle_editor_key(&mut editor, shift(KeyCode::Down));
        handle_editor_key(&mut editor, shift(KeyCode::Home));
        for _ in 0..6 {
            handle_editor_key(&mut editor, shift(KeyCode::Right));
        }
        assert_eq!(editor.selected_text().as_deref(), Some("\n\nTotals"));
        // Esc: first the selection, then the mode.
        handle_editor_key(&mut editor, key(KeyCode::Esc));
        assert!(editor.selection().is_none() && editor.insert_mode);
        handle_editor_key(&mut editor, ctrl('c'));
        assert_eq!(editor.copied.take(), Some(("fix: rounding of totals\n\nTotals use Decimal.".to_string(), true)));
        handle_editor_key(&mut editor, key(KeyCode::Esc));
        assert!(!editor.insert_mode);
        // By word, and all of it.
        let mut editor = typing("one two_2 three", 0, 4);
        handle_editor_key(&mut editor, KeyEvent::new(KeyCode::Right, KeyModifiers::CONTROL | KeyModifiers::SHIFT));
        assert_eq!(editor.selected_text().as_deref(), Some("two_2"));
        handle_editor_key(&mut editor, ctrl('a'));
        assert_eq!(editor.selected_text().as_deref(), Some("one two_2 three"));
    }

    /// What is selected is replaced by what is typed or pasted, taken
    /// out by Backspace and Delete alone, and cut by Ctrl+X; lines the
    /// selection ran over are joined.
    #[test]
    fn a_selection_is_replaced_deleted_and_cut() {
        let select = |text: &str| {
            let mut editor = typing(text, 0, 2);
            handle_editor_key(&mut editor, shift(KeyCode::Down));
            handle_editor_key(&mut editor, shift(KeyCode::Right));
            assert_eq!(editor.selected_text().as_deref(), Some("cd\nefg"));
            editor
        };
        let mut editor = select("abcd\nefgh");
        handle_editor_key(&mut editor, key(KeyCode::Char('X')));
        assert_eq!((editor.text().as_str(), editor.cursor_col), ("abXh", 3));
        assert_eq!(editor.anchor, None);
        let mut editor = select("abcd\nefgh");
        handle_editor_key(&mut editor, key(KeyCode::Backspace));
        assert_eq!((editor.text().as_str(), editor.cursor_col), ("abh", 2), "the selection only");
        let mut editor = select("abcd\nefgh");
        handle_editor_key(&mut editor, key(KeyCode::Delete));
        assert_eq!(editor.text(), "abh");
        let mut editor = select("abcd\nefgh");
        editor.insert_text("1\n2");
        assert_eq!(editor.lines, ["ab1", "2h"]);
        let mut editor = select("abcd\nefgh");
        handle_editor_key(&mut editor, ctrl('x'));
        assert_eq!(editor.text(), "abh");
        assert_eq!(editor.copied.take(), Some(("cd\nefg".to_string(), false)));
        // Nothing selected: Ctrl+X takes nothing.
        handle_editor_key(&mut editor, ctrl('x'));
        assert_eq!((editor.text().as_str(), editor.copied.take()), ("abh", None));
    }

    /// View-only mode: `v` starts a selection on the cursor's character,
    /// the moves grow it, `y` copies and ends it, `d` cuts it, Esc drops
    /// it without leaving the editor; `yy` and `dd` hand their line to
    /// the clipboard too; another key drops the selection and acts.
    #[test]
    fn v_selects_in_view_mode() {
        let mut editor = MultilineEditor::new("fix: cart\nbody");
        editor.cursor_col = 0;
        let press = |editor: &mut MultilineEditor, keys: &str| {
            for c in keys.chars() {
                assert_eq!(handle_editor_key(editor, key(KeyCode::Char(c))), EditorKeyOutcome::Handled);
            }
        };
        press(&mut editor, "v");
        assert_eq!(editor.selected_text().as_deref(), Some("f"), "the character under the cursor");
        press(&mut editor, "ll");
        assert_eq!(editor.selected_text().as_deref(), Some("fix"));
        press(&mut editor, "y");
        assert_eq!(editor.copied.take(), Some(("fix".to_string(), false)));
        assert_eq!(editor.anchor, None);
        // Esc drops the selection; the next one would leave the editor.
        press(&mut editor, "vj");
        assert_eq!(editor.selected_text().as_deref(), Some("x: cart\nbod"));
        assert_eq!(handle_editor_key(&mut editor, key(KeyCode::Esc)), EditorKeyOutcome::Handled);
        assert_eq!(editor.anchor, None);
        assert_eq!(handle_editor_key(&mut editor, key(KeyCode::Esc)), EditorKeyOutcome::Escape);
        // Cut.
        press(&mut editor, "0vld");
        assert_eq!(editor.text(), "fix: cart\ndy");
        assert_eq!(editor.copied.take(), Some(("bo".to_string(), false)));
        // Shift with an arrow selects here as well; `i` drops it and
        // goes to insert mode.
        handle_editor_key(&mut editor, shift(KeyCode::Right));
        assert_eq!(editor.selected_text().as_deref(), Some("dy"));
        press(&mut editor, "i");
        assert!(editor.anchor.is_none() && editor.insert_mode);
        handle_editor_key(&mut editor, key(KeyCode::Esc));
        // Whole lines go to the clipboard as well as into the register.
        press(&mut editor, "yy");
        assert_eq!(editor.copied.take(), Some(("dy".to_string(), false)));
        press(&mut editor, "dd");
        assert_eq!(editor.copied.take(), Some(("dy".to_string(), false)));
        assert_eq!(editor.text(), "fix: cart");
        handle_editor_key(&mut editor, ctrl('a'));
        assert_eq!(editor.selected_text().as_deref(), Some("fix: cart"));
    }

    #[test]
    fn open_line_below_enters_insert_mode() {
        let mut editor = MultilineEditor::new("top");
        handle_editor_key(&mut editor, key(KeyCode::Char('o')));
        assert!(editor.insert_mode);
        assert_eq!(editor.lines, vec!["top".to_string(), String::new()]);
        assert_eq!(editor.cursor_line, 1);
    }
}

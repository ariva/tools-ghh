//! One line of text with a cursor: the filter of the branches views and
//! the name inputs of their popups; the Options view uses it too, for its
//! filter and for the values typed there. The caller owns the text and the
//! cursor (a position in characters) and keeps the keys that mean
//! something else to it (Enter, Esc, Up, Down, Tab).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// What a key did to the line.
#[derive(Debug, PartialEq, Eq)]
pub enum LineEdit {
    /// Not a key of the line: the caller decides.
    Unhandled,
    /// The cursor moved (or the key did nothing); the text is the same.
    Moved,
    /// The text is different now: a filter is applied again, a name
    /// checked again.
    Changed,
}

/// Letters, digits and `_` make a word; `/`, `-`, `.` and spaces end it.
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Where Ctrl+Left / Ctrl+Right stop: the start of the word before, the
/// end of the word after.
fn word_step(chars: &[char], cursor: usize, forward: bool) -> usize {
    let mut at = cursor;
    // First over what is between words, then over the word itself.
    if forward {
        while at < chars.len() && !is_word(chars[at]) {
            at += 1;
        }
        while at < chars.len() && is_word(chars[at]) {
            at += 1;
        }
    } else {
        while at > 0 && !is_word(chars[at - 1]) {
            at -= 1;
        }
        while at > 0 && is_word(chars[at - 1]) {
            at -= 1;
        }
    }
    at
}

/// Apply one key to the line: arrows, Home / End (also Ctrl+A / Ctrl+E),
/// Ctrl+Left / Ctrl+Right by word, Backspace, Delete, Ctrl+U (empty the
/// line) and typed characters. Any other key changes nothing and is
/// `Unhandled`. A cursor past the end counts as at the end.
pub fn edit_line(text: &mut String, cursor: &mut usize, key: KeyEvent) -> LineEdit {
    let mut chars: Vec<char> = text.chars().collect();
    let at = (*cursor).min(chars.len());
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    // A character typed with Ctrl or Alt is a command for the caller.
    let plain = key.modifiers == KeyModifiers::NONE || key.modifiers == KeyModifiers::SHIFT;
    // Each arm: where the cursor goes, and whether the text changed.
    let (to, changed) = match key.code {
        KeyCode::Left if ctrl => (word_step(&chars, at, false), false),
        KeyCode::Right if ctrl => (word_step(&chars, at, true), false),
        KeyCode::Left => (at.saturating_sub(1), false),
        KeyCode::Right => ((at + 1).min(chars.len()), false),
        KeyCode::Home => (0, false),
        KeyCode::End => (chars.len(), false),
        KeyCode::Char('a') if ctrl => (0, false),
        KeyCode::Char('e') if ctrl => (chars.len(), false),
        KeyCode::Backspace if at > 0 => {
            chars.remove(at - 1);
            (at - 1, true)
        }
        KeyCode::Delete if at < chars.len() => {
            chars.remove(at);
            (at, true)
        }
        // At the start / at the end: nothing to remove, but still a key
        // of the line.
        KeyCode::Backspace | KeyCode::Delete => (at, false),
        KeyCode::Char('u') if ctrl => {
            let had = !chars.is_empty();
            chars.clear();
            (0, had)
        }
        KeyCode::Char(c) if plain => {
            chars.insert(at, c);
            (at + 1, true)
        }
        _ => return LineEdit::Unhandled,
    };
    *cursor = to;
    if changed {
        *text = chars.into_iter().collect();
        LineEdit::Changed
    } else {
        LineEdit::Moved
    }
}

/// Pasted text goes in at the cursor, as one line: line breaks and other
/// control characters are left out.
pub fn insert_text(text: &mut String, cursor: &mut usize, pasted: &str) {
    let mut chars: Vec<char> = text.chars().collect();
    let at = (*cursor).min(chars.len());
    let new: Vec<char> = pasted.chars().filter(|c| !c.is_control()).collect();
    *cursor = at + new.len();
    chars.splice(at..at, new);
    *text = chars.into_iter().collect();
}

/// The part of `text` a field `width` cells wide shows so that the cursor
/// is in it: `(shown, cursor inside shown)`. One cell is the cursor's own
/// when it stands after the last character.
pub fn window(text: &str, cursor: usize, width: usize) -> (String, usize) {
    let chars: Vec<char> = text.chars().collect();
    let at = cursor.min(chars.len());
    // At least one character and the cursor's cell, however narrow.
    let room = width.max(2) - 1;
    let start = if chars.len() <= room {
        0
    } else {
        // The cursor stays inside, the end of the text at the right edge.
        at.saturating_sub(room - 1).min(chars.len() - room)
    };
    let shown: String = chars.iter().skip(start).take(room).collect();
    (shown, at - start)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::CONTROL)
    }

    /// One walk through every key of the line: moving, typing and
    /// deleting at the cursor, the stops at both ends, words, characters
    /// that are longer than a byte, a paste, and the keys left to the caller.
    #[test]
    fn cursor_moves_and_text_is_edited_at_it() {
        let (mut text, mut cursor) = ("feature/sarch".to_string(), 13);
        let press = |text: &mut String, cursor: &mut usize, event| edit_line(text, cursor, event);
        // Back three, insert the missing letter in the middle.
        for _ in 0..4 {
            assert_eq!(press(&mut text, &mut cursor, key(KeyCode::Left)), LineEdit::Moved);
        }
        assert_eq!(press(&mut text, &mut cursor, key(KeyCode::Char('e'))), LineEdit::Changed);
        assert_eq!((text.as_str(), cursor), ("feature/search", 10));
        // Home / End and the stops at both ends.
        press(&mut text, &mut cursor, key(KeyCode::Home));
        assert_eq!(press(&mut text, &mut cursor, key(KeyCode::Left)), LineEdit::Moved);
        assert_eq!(press(&mut text, &mut cursor, key(KeyCode::Backspace)), LineEdit::Moved);
        assert_eq!((text.as_str(), cursor), ("feature/search", 0));
        press(&mut text, &mut cursor, key(KeyCode::Delete));
        assert_eq!((text.as_str(), cursor), ("eature/search", 0));
        press(&mut text, &mut cursor, key(KeyCode::End));
        assert_eq!(press(&mut text, &mut cursor, key(KeyCode::Delete)), LineEdit::Moved);
        press(&mut text, &mut cursor, key(KeyCode::Right));
        assert_eq!(cursor, 13);
        press(&mut text, &mut cursor, key(KeyCode::Backspace));
        assert_eq!((text.as_str(), cursor), ("eature/searc", 12));
        // Words: back to the start of "searc", then of "eature", and on.
        press(&mut text, &mut cursor, ctrl(KeyCode::Left));
        assert_eq!(cursor, 7);
        press(&mut text, &mut cursor, ctrl(KeyCode::Left));
        assert_eq!(cursor, 0);
        press(&mut text, &mut cursor, ctrl(KeyCode::Right));
        assert_eq!(cursor, 6);
        press(&mut text, &mut cursor, ctrl(KeyCode::Char('e')));
        assert_eq!(cursor, 12);
        press(&mut text, &mut cursor, ctrl(KeyCode::Char('a')));
        assert_eq!(cursor, 0);
        // Characters, not bytes; a cursor past the end is brought back.
        let (mut text, mut cursor) = ("žąsis".to_string(), 99);
        press(&mut text, &mut cursor, key(KeyCode::Left));
        press(&mut text, &mut cursor, key(KeyCode::Left));
        press(&mut text, &mut cursor, key(KeyCode::Backspace));
        assert_eq!((text.as_str(), cursor), ("žąis", 2));
        insert_text(&mut text, &mut cursor, "s\n\tū");
        assert_eq!((text.as_str(), cursor), ("žąsūis", 4));
        assert_eq!(press(&mut text, &mut cursor, ctrl(KeyCode::Char('u'))), LineEdit::Changed);
        assert_eq!((text.as_str(), cursor), ("", 0));
        // Not keys of the line.
        for code in [KeyCode::Enter, KeyCode::Esc, KeyCode::Up, KeyCode::Tab] {
            assert_eq!(press(&mut text, &mut cursor, key(code)), LineEdit::Unhandled);
        }
        assert_eq!(press(&mut text, &mut cursor, ctrl(KeyCode::Char('x'))), LineEdit::Unhandled);
    }

    /// A text longer than the field shows the part around the cursor;
    /// a field of no width does not panic.
    #[test]
    fn window_keeps_the_cursor_in_sight() {
        assert_eq!(window("abc", 3, 10), ("abc".into(), 3));
        // Ten cells: nine characters and the cursor's own.
        assert_eq!(window("0123456789abcdef", 16, 10), ("789abcdef".into(), 9));
        assert_eq!(window("0123456789abcdef", 0, 10), ("012345678".into(), 0));
        assert_eq!(window("0123456789abcdef", 12, 10), ("456789abc".into(), 8));
        assert_eq!(window("", 0, 0), (String::new(), 0));
    }
}

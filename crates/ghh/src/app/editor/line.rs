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
pub(crate) fn word_step(chars: &[char], cursor: usize, forward: bool) -> usize {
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

/// The selected part of the line, in characters: from the anchor to the
/// cursor, whichever is first. `None` when nothing is selected.
pub fn selection(text: &str, cursor: usize, anchor: Option<usize>) -> Option<(usize, usize)> {
    let len = text.chars().count();
    let (from, to) = (anchor?.min(len), cursor.min(len));
    (from != to).then_some((from.min(to), from.max(to)))
}

/// The selected text, for a copy.
pub fn selected_text(text: &str, cursor: usize, anchor: Option<usize>) -> Option<String> {
    let (from, to) = selection(text, cursor, anchor)?;
    Some(text.chars().skip(from).take(to - from).collect())
}

/// Take the selected text out of the line; the cursor stands where it was.
pub fn cut_selection(text: &mut String, cursor: &mut usize, anchor: &mut Option<usize>) -> Option<String> {
    let (from, to) = selection(text, *cursor, *anchor)?;
    let chars: Vec<char> = text.chars().collect();
    *text = chars[..from].iter().chain(&chars[to..]).collect();
    *cursor = from;
    *anchor = None;
    Some(chars[from..to].iter().collect())
}

/// Ctrl+C and Ctrl+X of an input: `None` for any other key; else the text
/// that was selected (a cut takes it out of the line), `Some(None)` when
/// nothing was.
pub fn copy_key(
    text: &mut String,
    cursor: &mut usize,
    anchor: &mut Option<usize>,
    key: KeyEvent,
) -> Option<Option<String>> {
    if !key.modifiers.contains(KeyModifiers::CONTROL) {
        return None;
    }
    match key.code {
        KeyCode::Char('c') => Some(selected_text(text, *cursor, *anchor)),
        KeyCode::Char('x') => Some(cut_selection(text, cursor, anchor)),
        _ => None,
    }
}

/// What a key means for the selection, asked before the keys of the input
/// itself: Shift with an arrow, Home or End grows it (also by word, with
/// Ctrl), Backspace and Delete remove it, a typed character takes its
/// place (the selection goes here, the caller types the character), any
/// other key drops it. `Unhandled`: the key is still the caller's.
pub fn select_key(text: &mut String, cursor: &mut usize, anchor: &mut Option<usize>, key: KeyEvent) -> LineEdit {
    let typed = key.modifiers == KeyModifiers::NONE || key.modifiers == KeyModifiers::SHIFT;
    match key.code {
        KeyCode::Left | KeyCode::Right | KeyCode::Home | KeyCode::End
            if key.modifiers.contains(KeyModifiers::SHIFT) =>
        {
            anchor.get_or_insert((*cursor).min(text.chars().count()));
            let mut moving = key;
            moving.modifiers.remove(KeyModifiers::SHIFT);
            edit_line(text, cursor, moving);
            LineEdit::Moved
        }
        KeyCode::Backspace | KeyCode::Delete if cut_selection(text, cursor, anchor).is_some() => LineEdit::Changed,
        KeyCode::Char(_) if typed => {
            cut_selection(text, cursor, anchor);
            LineEdit::Unhandled
        }
        _ => {
            *anchor = None;
            LineEdit::Unhandled
        }
    }
}

/// `edit_line` for an input that has a selection.
pub fn edit_line_selecting(
    text: &mut String,
    cursor: &mut usize,
    anchor: &mut Option<usize>,
    key: KeyEvent,
) -> LineEdit {
    match select_key(text, cursor, anchor, key) {
        LineEdit::Unhandled => edit_line(text, cursor, key),
        done => done,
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

    /// Shift with the arrows selects, also backwards and by word; the
    /// selection is copied, typed over, deleted, and dropped by a move.
    #[test]
    fn a_part_of_the_line_is_selected_and_replaced() {
        let shift = |code| KeyEvent::new(code, KeyModifiers::SHIFT);
        let (mut text, mut cursor, mut anchor) = ("feature/search".to_string(), 14, None);
        let press = |text: &mut String, cursor: &mut usize, anchor: &mut Option<usize>, event| {
            edit_line_selecting(text, cursor, anchor, event)
        };
        // Backwards over the last word.
        let word_back = KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT | KeyModifiers::CONTROL);
        assert_eq!(press(&mut text, &mut cursor, &mut anchor, word_back), LineEdit::Moved);
        assert_eq!(selection(&text, cursor, anchor), Some((8, 14)));
        assert_eq!(selected_text(&text, cursor, anchor).as_deref(), Some("search"));
        // A typed character takes its place.
        assert_eq!(press(&mut text, &mut cursor, &mut anchor, key(KeyCode::Char('x'))), LineEdit::Changed);
        assert_eq!((text.as_str(), cursor, anchor), ("feature/x", 9, None));
        // From the start, forwards; a move without Shift drops it.
        press(&mut text, &mut cursor, &mut anchor, key(KeyCode::Home));
        press(&mut text, &mut cursor, &mut anchor, shift(KeyCode::Right));
        press(&mut text, &mut cursor, &mut anchor, shift(KeyCode::Right));
        assert_eq!(selection(&text, cursor, anchor), Some((0, 2)));
        press(&mut text, &mut cursor, &mut anchor, key(KeyCode::Right));
        assert_eq!((selection(&text, cursor, anchor), cursor), (None, 3));
        // Backspace removes all of it, not one character more.
        press(&mut text, &mut cursor, &mut anchor, shift(KeyCode::End));
        assert_eq!(press(&mut text, &mut cursor, &mut anchor, key(KeyCode::Backspace)), LineEdit::Changed);
        assert_eq!((text.as_str(), cursor), ("fea", 3));
        // A cut gives the text; nothing selected, nothing cut.
        press(&mut text, &mut cursor, &mut anchor, shift(KeyCode::Home));
        assert_eq!(cut_selection(&mut text, &mut cursor, &mut anchor).as_deref(), Some("fea"));
        assert_eq!(cut_selection(&mut text, &mut cursor, &mut anchor), None);
        assert_eq!(text, "");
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

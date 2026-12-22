//! The text and cursor of the multi-line message editors, and the edits
//! on them. No keys here (`keys.rs` maps keys to these methods) and no
//! drawing.

/// One state of the text for undo: the lines, and the cursor's line and
/// column.
type Snapshot = (Vec<String>, usize, usize);

/// Generic vim-like multi-line text editor state, shared by squash message
/// and commit message editors.
pub struct MultilineEditor {
    /// The text, one entry per line; never empty (an empty text is one
    /// empty line).
    pub lines: Vec<String>,
    /// Index into `lines` of the line the cursor is on.
    pub cursor_line: usize,
    /// Cursor position in the line, in characters (not bytes). In insert
    /// mode it may stand after the last character.
    pub cursor_col: usize,
    /// True = insert mode; false = view-only command mode.
    pub insert_mode: bool,
    /// First key of a two-key command (`d` of `dd`, `c` of `cc`, `y` of
    /// `yy`), waiting for the second.
    pub pending: Option<char>,
    /// The line cut (`cc`, `dd`) or copied (`yy`) last, for `p` / `P`.
    /// Lives as long as the editor; not the system clipboard.
    pub register: Option<String>,
    /// The other end of the selection, as (line, column); the cursor is
    /// the end that moves. `None`: nothing is selected.
    pub anchor: Option<(usize, usize)>,
    /// What a key has just copied or cut, for the system clipboard, and
    /// whether it is the whole text. The editor writes no clipboard: the
    /// app takes this after the key (`App::flush_editor_copy`).
    pub copied: Option<(String, bool)>,
    /// The text as the last key left it: what `record` compares with to
    /// see an edit, also one made past the keys (a paste, the mouse, an
    /// earlier message).
    baseline: Snapshot,
    /// The states to go back to, the newest last. As long as the editor;
    /// not capped: a message is small.
    undo: Vec<Snapshot>,
    /// The states undone, for redo; a new edit empties it.
    redo: Vec<Snapshot>,
    /// The last edit was a typed letter: the next one belongs to the same
    /// undo step.
    typing: bool,
}

impl MultilineEditor {
    /// Create from a plain text string; newlines become separate lines.
    pub fn new(text: &str) -> Self {
        let lines: Vec<String> = text
            .split('\n')
            .map(|line| line.strip_suffix('\r').unwrap_or(line).to_string())
            .collect();
        Self::from_lines(lines)
    }

    /// Create from an already-split list of lines.
    /// Starts in command mode with the cursor after the first line's
    /// text; callers that open in insert mode set `insert_mode` themselves.
    pub fn from_lines(lines: Vec<String>) -> Self {
        let lines = if lines.is_empty() {
            vec![String::new()]
        } else {
            lines
        };
        let cursor_col = lines[0].chars().count();
        Self {
            baseline: (lines.clone(), 0, cursor_col),
            undo: Vec::new(),
            redo: Vec::new(),
            typing: false,
            lines,
            cursor_line: 0,
            cursor_col,
            insert_mode: false,
            pending: None,
            register: None,
            anchor: None,
            copied: None,
        }
    }

    /// Replace the whole text (an earlier message); the cursor goes to
    /// the end of the first line. Undo brings the text before back.
    pub fn set_text(&mut self, text: &str) {
        self.lines = Self::new(text).lines;
        self.cursor_line = 0;
        self.cursor_col = self.line_len();
        self.anchor = None;
        self.pending = None;
    }

    // ── Undo ──

    fn snapshot(&self) -> Snapshot {
        (self.lines.clone(), self.cursor_line, self.cursor_col)
    }

    /// Note an edit as one undo step; called before and after every key
    /// (`handle_editor_key`), so it sees what changed the text in between
    /// as well. `typed`: the key typed a letter — a run of them is one
    /// step, ended by a blank, a move of the cursor or any other edit.
    pub fn record(&mut self, typed: bool) {
        let cursor = (self.cursor_line, self.cursor_col);
        if self.lines == self.baseline.0 {
            // Only the cursor moved, at most: undo puts it back where the
            // next edit starts.
            if cursor != (self.baseline.1, self.baseline.2) {
                self.typing = false;
                (self.baseline.1, self.baseline.2) = cursor;
            }
            return;
        }
        let now = self.snapshot();
        let before = std::mem::replace(&mut self.baseline, now);
        if !(typed && self.typing) {
            self.undo.push(before);
        }
        self.redo.clear();
        self.typing = typed;
    }

    /// Back to the text before the last step. Nothing to undo: nothing
    /// happens.
    pub fn undo(&mut self) {
        if let Some(step) = self.undo.pop() {
            self.redo.push(self.snapshot());
            self.restore(step);
        }
    }

    /// Forward again to what the last undo took away.
    pub fn redo(&mut self) {
        if let Some(step) = self.redo.pop() {
            self.undo.push(self.snapshot());
            self.restore(step);
        }
    }

    fn restore(&mut self, (lines, line, col): Snapshot) {
        (self.lines, self.cursor_line, self.cursor_col) = (lines, line, col);
        self.anchor = None;
        self.pending = None;
        self.typing = false;
        self.clamp_col();
        self.baseline = self.snapshot();
    }

    /// Return all lines joined with newlines, trimmed. Does **not** strip `#` comments.
    pub fn text(&self) -> String {
        self.lines.join("\n").trim().to_string()
    }

    /// Length of the cursor's line in characters.
    pub fn line_len(&self) -> usize {
        self.lines
            .get(self.cursor_line)
            .map(|l| l.chars().count())
            .unwrap_or(0)
    }

    /// Bring the cursor back inside its line after the line or the mode
    /// changed: in insert mode up to after the last character, in command
    /// mode onto the last character.
    pub fn clamp_col(&mut self) {
        let len = self.line_len();
        let max = if self.insert_mode || len == 0 {
            len
        } else {
            len - 1
        };
        self.cursor_col = self.cursor_col.min(max);
    }

    // ── Selection ──

    /// The selection in reading order: from (line, column) up to, not
    /// including, (line, column). `None` when nothing is selected. In
    /// view-only mode the cursor stands on a character, and that one
    /// belongs to the selection.
    pub fn selection(&self) -> Option<((usize, usize), (usize, usize))> {
        let inside = |(line, col): (usize, usize)| {
            let line = line.min(self.lines.len().saturating_sub(1));
            (line, col.min(self.lines[line].chars().count()))
        };
        let (anchor, cursor) = (inside(self.anchor?), inside((self.cursor_line, self.cursor_col)));
        let (from, mut to) = if anchor <= cursor { (anchor, cursor) } else { (cursor, anchor) };
        if !self.insert_mode {
            to.1 = (to.1 + 1).min(self.lines[to.0].chars().count());
        }
        (from != to).then_some((from, to))
    }

    /// The selected text, its lines joined with `\n`.
    pub fn selected_text(&self) -> Option<String> {
        let ((first, from), (last, to)) = self.selection()?;
        let part = |line: usize, from: usize, to: usize| -> String {
            self.lines[line].chars().skip(from).take(to.saturating_sub(from)).collect()
        };
        if first == last {
            return Some(part(first, from, to));
        }
        let mut parts = vec![part(first, from, usize::MAX)];
        parts.extend(self.lines[first + 1..last].iter().cloned());
        parts.push(part(last, 0, to));
        Some(parts.join("\n"))
    }

    /// Take the selected text out; the cursor goes to where it started.
    /// Returns what was taken.
    pub fn delete_selection(&mut self) -> Option<String> {
        let text = self.selected_text()?;
        let ((first, from), (last, to)) = self.selection()?;
        let mut joined: String = self.lines[first].chars().take(from).collect();
        joined.extend(self.lines[last].chars().skip(to));
        self.lines.splice(first..=last, [joined]);
        (self.cursor_line, self.cursor_col) = (first, from);
        self.anchor = None;
        self.clamp_col();
        Some(text)
    }

    /// Before an edit: what is selected goes, and so does a selection
    /// that is empty. `true`: text was taken out.
    fn replace_selection(&mut self) -> bool {
        let had = self.delete_selection().is_some();
        self.anchor = None;
        had
    }

    /// Select the whole text.
    pub fn select_all(&mut self) {
        self.anchor = Some((0, 0));
        self.move_doc_end();
    }

    /// Select the word at (line, column), or the one character there
    /// when it is not in a word. Letters, digits and `_` make a word.
    pub fn select_word_at(&mut self, line: usize, col: usize) {
        let Some(chars) = self.lines.get(line).map(|text| text.chars().collect::<Vec<_>>()) else {
            return;
        };
        if chars.is_empty() {
            return;
        }
        let at = col.min(chars.len() - 1);
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let (mut from, mut to) = (at, at + 1);
        if word(chars[at]) {
            while from > 0 && word(chars[from - 1]) {
                from -= 1;
            }
            while to < chars.len() && word(chars[to]) {
                to += 1;
            }
        }
        self.select_range((line, from), (line, to));
    }

    /// Select the whole of `line`.
    pub fn select_line(&mut self, line: usize) {
        let len = self.lines.get(line).map_or(0, |text| text.chars().count());
        self.select_range((line, 0), (line, len));
    }

    /// Select from `from` up to, not including, `to`: the cursor at the
    /// end (in view-only mode on the last character).
    fn select_range(&mut self, from: (usize, usize), to: (usize, usize)) {
        self.anchor = Some(from);
        self.cursor_line = to.0;
        self.cursor_col = if self.insert_mode { to.1 } else { to.1.saturating_sub(1).max(from.1) };
    }

    /// The cursor to the start of the word before it, or the end of the
    /// word after it, inside its line.
    pub fn move_word(&mut self, forward: bool) {
        let chars: Vec<char> = self.lines[self.cursor_line].chars().collect();
        self.cursor_col = crate::app::editor::line::word_step(&chars, self.cursor_col.min(chars.len()), forward);
        self.clamp_col();
    }

    /// Leave insert mode vim-style: cursor steps one column left and clamps
    /// onto the last character of the line.
    pub fn exit_insert_mode(&mut self) {
        self.insert_mode = false;
        self.pending = None;
        if self.cursor_col > 0 {
            self.cursor_col -= 1;
        }
        self.clamp_col();
    }

    pub fn move_left(&mut self) {
        if self.cursor_col > 0 {
            self.cursor_col -= 1;
        }
    }

    /// One character right, up to after the last one (the insert-mode
    /// limit; command mode has its own `l` in `keys.rs`).
    pub fn move_right(&mut self) {
        if self.cursor_col < self.line_len() {
            self.cursor_col += 1;
        }
    }

    /// Vim `o`: open an empty line below the cursor and enter insert mode.
    pub fn open_line_below(&mut self) {
        self.cursor_line += 1;
        self.lines.insert(self.cursor_line, String::new());
        self.cursor_col = 0;
        self.insert_mode = true;
    }

    /// Vim `O`: open an empty line above the cursor and enter insert mode.
    pub fn open_line_above(&mut self) {
        self.lines.insert(self.cursor_line, String::new());
        self.cursor_col = 0;
        self.insert_mode = true;
    }

    pub fn move_up(&mut self) {
        if self.cursor_line > 0 {
            self.cursor_line -= 1;
            self.clamp_col();
        }
    }

    pub fn move_down(&mut self) {
        if self.cursor_line + 1 < self.lines.len() {
            self.cursor_line += 1;
            self.clamp_col();
        }
    }

    pub fn move_line_start(&mut self) {
        self.cursor_col = 0;
    }

    pub fn move_line_end(&mut self) {
        self.cursor_col = self.line_len();
        self.clamp_col();
    }

    pub fn move_doc_start(&mut self) {
        self.cursor_line = 0;
        self.cursor_col = 0;
        self.clamp_col();
    }

    pub fn move_doc_end(&mut self) {
        self.cursor_line = self.lines.len().saturating_sub(1);
        self.cursor_col = self.line_len();
        self.clamp_col();
    }

    /// Put `c` in at the cursor; the cursor moves after it.
    pub fn insert_char(&mut self, c: char) {
        self.replace_selection();
        if self.cursor_line >= self.lines.len() {
            return;
        }
        let line = &mut self.lines[self.cursor_line];
        // The cursor counts characters; `String::insert` wants a byte offset.
        let byte_pos = line
            .char_indices()
            .nth(self.cursor_col)
            .map(|(i, _)| i)
            .unwrap_or(line.len());
        line.insert(byte_pos, c);
        self.cursor_col += 1;
    }

    /// Pasted text goes in at the cursor; its line breaks (`\n`, `\r\n`
    /// or `\r`) split the line.
    pub fn insert_text(&mut self, text: &str) {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        for ch in normalized.chars() {
            match ch {
                '\n' => self.split_line(),
                c => self.insert_char(c),
            }
        }
    }

    /// Remove the character before the cursor. At the start of a line the
    /// line is joined to the one above, the cursor at the joint. With a
    /// selection: only that goes.
    pub fn backspace(&mut self) {
        if self.replace_selection() {
            return;
        }
        if self.cursor_col > 0 {
            let cursor = self.cursor_col;
            let line = &mut self.lines[self.cursor_line];
            let byte_pos = line
                .char_indices()
                .nth(cursor - 1)
                .map(|(i, _)| i)
                .unwrap_or(0);
            line.remove(byte_pos);
            self.cursor_col -= 1;
        } else if self.cursor_line > 0 {
            let rest = self.lines.remove(self.cursor_line);
            self.cursor_line -= 1;
            let prev_len = self.lines[self.cursor_line].chars().count();
            self.lines[self.cursor_line].push_str(&rest);
            self.cursor_col = prev_len;
        }
    }

    /// Remove the character under the cursor. After the last character
    /// the next line is joined to this one. The cursor stays where it is.
    /// With a selection: only that goes.
    pub fn delete_at(&mut self) {
        if self.replace_selection() {
            return;
        }
        let len = self.line_len();
        if self.cursor_col < len {
            let cursor = self.cursor_col;
            let line = &mut self.lines[self.cursor_line];
            let byte_pos = line
                .char_indices()
                .nth(cursor)
                .map(|(i, _)| i)
                .unwrap_or(line.len());
            line.remove(byte_pos);
        } else if self.cursor_line + 1 < self.lines.len() {
            let next = self.lines.remove(self.cursor_line + 1);
            self.lines[self.cursor_line].push_str(&next);
        }
    }

    /// Enter: what is right of the cursor becomes a new line below; the
    /// cursor goes to its start.
    pub fn split_line(&mut self) {
        self.replace_selection();
        if self.cursor_line >= self.lines.len() {
            self.lines.push(String::new());
            self.cursor_line += 1;
            self.cursor_col = 0;
            return;
        }
        let cursor = self.cursor_col;
        let line = &self.lines[self.cursor_line];
        let byte_pos = line
            .char_indices()
            .nth(cursor)
            .map(|(i, _)| i)
            .unwrap_or(line.len());
        let remainder = line[byte_pos..].to_string();
        self.lines[self.cursor_line].truncate(byte_pos);
        self.cursor_line += 1;
        self.lines.insert(self.cursor_line, remainder);
        self.cursor_col = 0;
    }

    /// `cc` / `dd`: take the current line out and keep it for `p` / `P`.
    pub fn cut_line(&mut self) {
        self.register = self.lines.get(self.cursor_line).cloned();
        self.delete_line();
    }

    /// `yy`: keep a copy of the current line for `p` / `P`.
    pub fn yank_line(&mut self) {
        self.register = self.lines.get(self.cursor_line).cloned();
    }

    /// `p` (below the current line) / `P` (above it): put the kept line
    /// in; the cursor goes to its start. Nothing kept, nothing happens.
    pub fn paste_line(&mut self, above: bool) {
        let Some(line) = self.register.clone() else {
            return;
        };
        let at = match above {
            true => self.cursor_line.min(self.lines.len()),
            false => (self.cursor_line + 1).min(self.lines.len()),
        };
        self.lines.insert(at, line);
        self.cursor_line = at;
        self.cursor_col = 0;
    }

    /// Alt+Down / Alt+Up: swap the current line with the one below or
    /// above; the cursor stays on the line that moved. At the first or
    /// last line there is nowhere to go.
    pub fn move_line(&mut self, down: bool) {
        let to = match down {
            true if self.cursor_line + 1 < self.lines.len() => self.cursor_line + 1,
            false if self.cursor_line > 0 => self.cursor_line - 1,
            _ => return,
        };
        self.lines.swap(self.cursor_line, to);
        self.cursor_line = to;
        self.clamp_col();
    }

    /// Remove the cursor's line without keeping it. The only line is
    /// emptied instead: the editor always has one.
    pub fn delete_line(&mut self) {
        if self.lines.len() > 1 {
            self.lines.remove(self.cursor_line);
            if self.cursor_line >= self.lines.len() {
                self.cursor_line = self.lines.len() - 1;
            }
        } else {
            self.lines[0].clear();
            self.cursor_col = 0;
            return;
        }
        self.clamp_col();
    }
}

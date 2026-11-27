//! The text and cursor of the multi-line message editors, and the edits
//! on them. No keys here (`keys.rs` maps keys to these methods) and no
//! drawing.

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
            lines,
            cursor_line: 0,
            cursor_col,
            insert_mode: false,
            pending: None,
            register: None,
        }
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
    /// line is joined to the one above, the cursor at the joint.
    pub fn backspace(&mut self) {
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
    pub fn delete_at(&mut self) {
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

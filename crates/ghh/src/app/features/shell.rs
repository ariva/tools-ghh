//! The shell inside ghh (ticket G-0054). `!` opens a popup with the
//! user's own shell on a pseudo terminal, in the folder of the
//! repository: its completion, its history, `vim`, `git rebase -i`.
//! Every key goes to the shell. `Ctrl+\` hides the popup and leaves the
//! shell alive, `!` shows it again; `exit` in the shell ends it.
//!
//! Every repository opened in this ghh has its own shell (ticket
//! G-0056): the shell of a repository that is left is kept alive and
//! comes back with the repository.
//!
//! The popup is a window for the mouse: the title moves it, the borders
//! resize it, the buttons in the title hide it, change its size and end
//! the shell; a click beside it hides it.
//!
//! What the shell prints is read by `vt100` (a terminal emulator) and
//! drawn by `tui-term` (`ui/popups/shell.rs`).

use crate::app::App;
use crate::app::models::{ConfirmAction, Mode};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use ratatui::layout::Rect;
use std::io::{Read, Write};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};
use std::time::Instant;

/// Lines of what scrolled off the top that are kept.
// ponytail: fixed; a setting when somebody needs another number.
const KEPT_LINES: usize = 10_000;
/// Rows one notch of the wheel scrolls.
const WHEEL_ROWS: usize = 3;
/// Pieces of output taken in one turn of the main loop (8 KiB each): a
/// command that prints without end must not keep the loop from drawing.
const PIECES_A_TURN: usize = 64;
/// Turns of the main loop that come quickly after a key or after output:
/// the echo of a typed letter must not wait for the usual 50 ms.
const QUICK_TURNS: u8 = 6;
/// How long a quick turn waits for input, in milliseconds.
const QUICK_WAIT: u16 = 8;

/// The smallest terminal the shell is given, whatever the window: on a
/// screen of one row `vt100` 0.16 subtracts below zero when a line
/// wraps, and ghh would end with it. A smaller popup shows the top left
/// part.
const SMALLEST: (u16, u16) = (4, 20);

/// A shell on a pseudo terminal and the screen it has drawn so far.
pub struct Shell {
    parser: vt100::Parser,
    /// What the shell printed, from the thread that reads it.
    output: Receiver<Vec<u8>>,
    writer: Box<dyn Write + Send>,
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    /// Rows and columns the shell was last told.
    size: (u16, u16),
    /// Quick turns of the main loop still to come.
    quick: u8,
    /// How much of the question for the cursor the output ended with.
    asked: usize,
}

/// What a program prints to ask where the cursor is.
const CURSOR_QUESTION: &[u8] = b"\x1b[6n";

/// How often `piece` asks for the cursor. `seen`: how much of a question
/// the output before it ended with, and after the call this one: reading
/// may cut the question in two.
fn cursor_questions(seen: &mut usize, piece: &[u8]) -> usize {
    let mut asked = 0;
    for byte in piece {
        // No part of the question repeats inside it but its first byte.
        *seen = match (*byte == CURSOR_QUESTION[*seen], *byte == CURSOR_QUESTION[0]) {
            (true, _) => *seen + 1,
            (false, true) => 1,
            (false, false) => 0,
        };
        if *seen == CURSOR_QUESTION.len() {
            (asked, *seen) = (asked + 1, 0);
        }
    }
    asked
}

/// How large the popup is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PopupSize {
    /// Nearly the whole screen, or where the mouse has put it.
    #[default]
    Normal,
    /// The whole screen.
    Whole,
    /// The lower half: the view stays readable above.
    Lower,
}

/// What the mouse holds of the popup while a button is down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    /// The title, this many columns right of the popup's left edge.
    Title(u16),
    /// Borders: left, right, top, bottom. A corner is two of them.
    Borders(bool, bool, bool, bool),
}

/// The buttons in the title of the popup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Hide,
    Size,
    End,
}

/// The shell of the open repository, when one was started, its popup
/// and where the mouse has put it. The place is kept while ghh runs,
/// also for the next shell and the next repository.
#[derive(Default)]
pub struct ShellState {
    pub shell: Option<Shell>,
    /// The living shells of the repositories that were left, by the
    /// root of each.
    // ponytail: no limit; each is a shell the user started and can end.
    kept: HashMap<PathBuf, Shell>,
    pub shown: bool,
    pub size: PopupSize,
    /// Where the mouse has put the popup of size `Normal`.
    pub placed: Option<Rect>,
    held: Option<Held>,
    /// The last click on the title: a second one soon after changes the
    /// size.
    title_clicked: Option<Instant>,
}

impl ShellState {
    /// The repository at `root` is left: its shell is kept alive, out of
    /// sight.
    pub fn leave(&mut self, root: PathBuf) {
        self.shown = false;
        self.held = None;
        if let Some(shell) = self.shell.take() {
            self.kept.insert(root, shell);
        }
    }

    /// The repository at `root` is opened: the shell it was left with
    /// is its shell again, hidden until `!`.
    pub fn enter(&mut self, root: &Path) {
        self.shell = self.kept.remove(root);
    }

    /// How many shells live for the repository at `root`, which is the
    /// open one when `current`.
    // ponytail: one at most today; a number, so that the list of
    // repositories and its Details need no change when there are more.
    pub fn count_for(&self, root: &Path, current: bool) -> usize {
        usize::from(current && self.shell.is_some()) + usize::from(self.kept.contains_key(root))
    }
}

impl Shell {
    /// Start the user's shell in `dir` with `values` in its environment,
    /// on a terminal of `rows` × `columns`.
    fn start(dir: &Path, rows: u16, columns: u16, values: Vec<(&'static str, String)>) -> Result<Shell, String> {
        fn said(error: impl std::fmt::Display) -> String {
            error.to_string()
        }
        let pair = native_pty_system().openpty(pty_size(rows, columns)).map_err(said)?;
        // Tests: not the developer's shell, whose prompt and start files
        // nobody here knows.
        #[cfg(test)]
        let mut command = CommandBuilder::new("sh");
        #[cfg(not(test))]
        let mut command = CommandBuilder::new_default_prog();
        command.cwd(dir);
        // What `vt100` understands; the name of the terminal ghh itself
        // runs in would promise more.
        command.env("TERM", "xterm-256color");
        for (name, value) in values {
            command.env(name, value);
        }
        let child = pair.slave.spawn_command(command).map_err(said)?;
        // Only the shell holds the other end now: when it ends, reading
        // ends.
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().map_err(said)?;
        let writer = pair.master.take_writer().map_err(said)?;
        // Bounded: a command that prints faster than ghh draws waits.
        let (sender, output) = sync_channel(PIECES_A_TURN);
        std::thread::spawn(move || {
            let mut piece = [0u8; 8192];
            loop {
                match reader.read(&mut piece) {
                    Ok(0) | Err(_) => break,
                    Ok(length) => {
                        if sender.send(piece[..length].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        Ok(Shell {
            parser: vt100::Parser::new(rows, columns, KEPT_LINES),
            output,
            writer,
            master: pair.master,
            child,
            size: (rows, columns),
            quick: QUICK_TURNS,
            asked: 0,
        })
    }

    /// The screen as the shell has drawn it.
    pub fn screen(&self) -> &vt100::Screen {
        self.parser.screen()
    }

    /// Rows scrolled back from the end.
    pub fn scrolled(&self) -> usize {
        self.screen().scrollback()
    }

    /// Take in what the shell printed since the last turn. `true`: the
    /// shell has ended.
    fn read(&mut self) -> bool {
        self.quick = self.quick.saturating_sub(1);
        for _ in 0..PIECES_A_TURN {
            match self.output.try_recv() {
                Ok(piece) => {
                    self.parser.process(&piece);
                    self.quick = QUICK_TURNS;
                    // A program that asks where the cursor is waits for
                    // the answer. The console of Windows asks before it
                    // prints anything at all.
                    for _ in 0..cursor_questions(&mut self.asked, &piece) {
                        let (row, column) = self.parser.screen().cursor_position();
                        self.write(format!("\x1b[{};{}R", row + 1, column + 1).as_bytes());
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return true,
            }
        }
        // Reading does not end on every system when the shell does, and
        // not while a program the shell left behind holds the terminal.
        matches!(self.child.try_wait(), Ok(Some(_)))
    }

    /// Send `bytes` to the shell as if typed. A shell that has ended
    /// takes nothing; `read` sees that it has.
    // ponytail: written on the main thread; a pasted text larger than the
    // terminal's buffer waits there until the program has read it. A
    // writer thread when that is ever felt.
    fn write(&mut self, bytes: &[u8]) {
        let _ = self.writer.write_all(bytes).and_then(|()| self.writer.flush());
        self.quick = QUICK_TURNS;
    }

    /// Tell the shell the size of its popup when it has changed.
    fn resize(&mut self, rows: u16, columns: u16) {
        if self.size == (rows, columns) {
            return;
        }
        self.size = (rows, columns);
        self.parser.screen_mut().set_size(rows, columns);
        let _ = self.master.resize(pty_size(rows, columns));
    }

    /// Does a program run in the shell (`vim`, a build), and not only the
    /// shell wait at its prompt?
    fn busy(&self) -> bool {
        // The program in front on the terminal is not the shell itself.
        #[cfg(unix)]
        let busy = match (self.master.process_group_leader(), self.child.process_id()) {
            (Some(front), Some(shell)) => i64::from(front) != i64::from(shell),
            _ => false,
        };
        // Elsewhere only a program that took the whole screen is seen.
        #[cfg(not(unix))]
        let busy = self.screen().alternate_screen();
        busy
    }

    /// Scroll back by `rows` (negative: towards the end).
    fn scroll(&mut self, rows: isize) {
        let now = self.scrolled().saturating_add_signed(rows);
        // `vt100` stops at the first line it has kept.
        self.parser.screen_mut().set_scrollback(now);
    }
}

impl Drop for Shell {
    /// ghh ends: the shell goes too, as when its terminal window is
    /// closed.
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

fn pty_size(rows: u16, cols: u16) -> PtySize {
    PtySize { rows, cols, pixel_width: 0, pixel_height: 0 }
}

/// What of the popup is under the mouse at this cell, for a drag: a
/// border, a corner (the two cells of each border next to it, so that
/// it is not one cell to hit), or the title between the upper corners.
/// Nothing inside the popup.
fn held_at(popup: Rect, column: u16, row: u16) -> Option<Held> {
    let (first, last) = (column == popup.x, column + 1 == popup.right());
    let (upper, lower) = (row == popup.y, row + 1 == popup.bottom());
    // Next to a corner, along a border.
    let near_left = column <= popup.x + 1;
    let near_right = column + 2 >= popup.right();
    let near_top = row <= popup.y + 1;
    let near_bottom = row + 2 >= popup.bottom();
    let left = first || ((upper || lower) && near_left);
    let right = last || ((upper || lower) && near_right);
    let top = upper && (near_left || near_right) || ((first || last) && near_top);
    let bottom = lower || ((first || last) && near_bottom);
    match (left || right || top || bottom, upper) {
        (true, _) => Some(Held::Borders(left, right, top, bottom)),
        (false, true) => Some(Held::Title(column - popup.x)),
        (false, false) => None,
    }
}

/// Is `key` the one that hides the popup? `Ctrl+\`; a terminal that does
/// not tell keys apart sends it as the byte that crossterm reads as
/// `Ctrl+4`.
fn hides(key: KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('\\') | KeyCode::Char('4'))
}

/// The byte `Ctrl` + `letter` is for a program on a terminal.
fn control_byte(letter: char) -> Option<u8> {
    Some(match letter {
        'a'..='z' => letter as u8 - b'a' + 1,
        'A'..='Z' => letter as u8 - b'A' + 1,
        ' ' | '@' | '2' => 0,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '/' | '7' => 0x1f,
        '?' | '8' => 0x7f,
        _ => return None,
    })
}

/// What a terminal sends a program for `key` (xterm's sequences).
/// `application_cursor`: the program asked for the other form of the
/// arrow keys (`vim`, `less` do). Empty for a key that has none.
fn key_bytes(key: KeyEvent, application_cursor: bool) -> Vec<u8> {
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let control = key.modifiers.contains(KeyModifiers::CONTROL);
    // xterm's number for the modifiers held, 1 for none.
    let held = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(control);
    let letter_key = |last: char| match held {
        1 => format!("\x1b[{last}"),
        _ => format!("\x1b[1;{held}{last}"),
    };
    let number_key = |number: u8| match held {
        1 => format!("\x1b[{number}~"),
        _ => format!("\x1b[{number};{held}~"),
    };
    let arrow = |last: char| match (application_cursor, held) {
        (true, 1) => format!("\x1bO{last}"),
        _ => letter_key(last),
    };
    // Alt + a key is Esc, then the key.
    let with_alt = |text: &str| match alt {
        true => format!("\x1b{text}"),
        false => text.to_string(),
    };
    let text = match key.code {
        KeyCode::Char(letter) => {
            let mut bytes = Vec::new();
            if alt {
                bytes.push(0x1b);
            }
            match control.then(|| control_byte(letter)).flatten() {
                Some(byte) => bytes.push(byte),
                None => bytes.extend_from_slice(letter.encode_utf8(&mut [0; 4]).as_bytes()),
            }
            return bytes;
        }
        KeyCode::Enter => with_alt("\r"),
        KeyCode::Tab => with_alt("\t"),
        KeyCode::BackTab => "\x1b[Z".to_string(),
        KeyCode::Backspace => with_alt(if control { "\x08" } else { "\x7f" }),
        KeyCode::Esc => "\x1b".to_string(),
        KeyCode::Up => arrow('A'),
        KeyCode::Down => arrow('B'),
        KeyCode::Right => arrow('C'),
        KeyCode::Left => arrow('D'),
        KeyCode::Home => arrow('H'),
        KeyCode::End => arrow('F'),
        KeyCode::Insert => number_key(2),
        KeyCode::Delete => number_key(3),
        KeyCode::PageUp => number_key(5),
        KeyCode::PageDown => number_key(6),
        KeyCode::F(number @ 1..=4) => {
            let last = ['P', 'Q', 'R', 'S'][usize::from(number) - 1];
            match held {
                1 => format!("\x1bO{last}"),
                _ => letter_key(last),
            }
        }
        KeyCode::F(number @ 5..=12) => number_key([15, 17, 18, 19, 20, 21, 23, 24][usize::from(number) - 5]),
        _ => String::new(),
    };
    text.into_bytes()
}

/// What a terminal sends for pasted `text`: line ends as the Enter key,
/// and between the marks of a paste when the program asked for them (so
/// a shell does not run pasted lines one by one).
fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    match bracketed {
        true => format!("\x1b[200~{text}\x1b[201~").into_bytes(),
        false => text.into_bytes(),
    }
}

impl App {
    /// Is the popup of the shell on screen? It then has every key.
    pub fn shell_shown(&self) -> bool {
        self.shell.shown && self.shell.shell.is_some()
    }

    /// How long the main loop may wait for input this turn, in
    /// milliseconds: shorter while the shell is being typed into or
    /// prints.
    pub fn loop_wait(&self) -> u16 {
        match self.shell.shell.as_ref() {
            Some(shell) if self.shell.shown && shell.quick > 0 => QUICK_WAIT,
            _ => 50,
        }
    }

    /// The popup of the shell on the screen as it is now.
    pub(crate) fn shell_popup_rect(&self) -> Option<Rect> {
        Some(crate::app::layout::shell_popup_rect_in(Self::screen_area()?, self.shell.size, self.shell.placed))
    }

    /// Where the shell is drawn: inside the border of its popup.
    fn shell_inner_rect(&self) -> Option<Rect> {
        let popup = self.shell_popup_rect()?;
        Some(Rect::new(popup.x + 1, popup.y + 1, popup.width.saturating_sub(2), popup.height.saturating_sub(2)))
    }

    /// Rows and columns the shell is told for its popup.
    fn shell_size(&self) -> Option<(u16, u16)> {
        let inner = self.shell_inner_rect()?;
        Some((inner.height.max(SMALLEST.0), inner.width.max(SMALLEST.1)))
    }

    /// What is selected, for the shell's environment: `GHH_HASH`,
    /// `GHH_BRANCH`, `GHH_FILE` (in the repository), `GHH_PATH` (whole).
    fn shell_values(&self) -> Vec<(&'static str, String)> {
        let file = (self.staging.as_ref())
            .and_then(|staging| staging.selected_file())
            .map(|file| file.path.clone())
            .or_else(|| self.picked_diff_path().map(str::to_string));
        let path = file.as_ref().map(|file| self.repo_path.join(file).display().to_string());
        [
            ("GHH_HASH", self.selected_commit().map(|commit| commit.hash.clone())),
            ("GHH_BRANCH", crate::git::current_branch(&self.repo_path)),
            ("GHH_FILE", file),
            ("GHH_PATH", path),
        ]
        .into_iter()
        .filter_map(|(name, value)| Some((name, value?)))
        .collect()
    }

    /// `!`: show the shell, started now when none lives.
    pub(crate) fn open_shell(&mut self) {
        if self.shell.shell.is_none() {
            let Some((rows, columns)) = self.shell_size() else {
                return;
            };
            // ponytail: the values are those of the moment the shell
            // starts. A living shell cannot be told new ones without
            // typing into it.
            match Shell::start(&self.repo_path, rows, columns, self.shell_values()) {
                Ok(shell) => self.shell.shell = Some(shell),
                Err(error) => {
                    self.status_message = Some(format!("The shell did not start: {error}"));
                    return;
                }
            }
        }
        self.shell.shown = true;
    }

    /// Hide the popup; the shell lives on. What it did to the repository
    /// is read.
    fn hide_shell(&mut self) {
        self.shell.shown = false;
        self.shell.held = None;
        self.status_message = Some("Shell hidden, still running: ! shows it again.".to_string());
        self.refresh_working_tree();
    }

    /// Once a turn of the main loop: the size of the popup, what the
    /// shell printed, and whether it has ended.
    pub fn poll_shell(&mut self) {
        // The shells of the repositories that were left are read too: a
        // program that prints must not wait for its repository to be
        // opened again. One that has ended is forgotten.
        self.shell.kept.retain(|_, shell| !shell.read());
        let size = self.shell.shown.then(|| self.shell_size()).flatten();
        let Some(shell) = self.shell.shell.as_mut() else {
            return;
        };
        if let Some((rows, columns)) = size {
            shell.resize(rows, columns);
        }
        if shell.read() {
            self.end_shell();
        }
    }

    /// The shell is gone, or goes now: the popup with it. Where the
    /// popup was stays for the next shell.
    pub(crate) fn end_shell(&mut self) {
        // It ended by itself under the question whether to end it.
        if self.asking_to_end_shell() {
            self.nav.pop();
        }
        self.shell.shell = None;
        self.shell.shown = false;
        self.shell.held = None;
        self.status_message = Some("The shell has ended.".to_string());
        self.refresh_working_tree();
    }

    /// `[x]`: ask whether the shell is to end, Yes selected. The
    /// question says when a program runs in it: what that holds unsaved
    /// is lost with the shell.
    fn close_shell(&mut self) {
        let busy = self.shell.shell.as_ref().is_some_and(Shell::busy);
        self.shell.held = None;
        self.nav.push(Mode::Confirm(ConfirmAction::EndShell { busy }, true));
    }

    /// Is the question of `[x]` open? It lies over the popup and has the
    /// keys and the mouse until it is answered.
    fn asking_to_end_shell(&self) -> bool {
        matches!(self.mode(), Mode::Confirm(ConfirmAction::EndShell { .. }, _))
    }

    /// Do the keys, the mouse and pasted text go to the shell now?
    pub fn shell_has_input(&self) -> bool {
        self.shell_shown() && !self.asking_to_end_shell()
    }

    /// `[+]`, or a double click on the title: the next size.
    fn next_shell_size(&mut self) {
        self.shell.size = match self.shell.size {
            PopupSize::Normal => PopupSize::Whole,
            PopupSize::Whole => PopupSize::Lower,
            PopupSize::Lower => PopupSize::Normal,
        };
    }

    /// A key while the popup is shown: the hide key and the scroll keys
    /// are ghh's, every other one is the shell's. Never quits.
    pub(crate) fn handle_shell_key(&mut self, key: KeyEvent) -> bool {
        if hides(key) {
            self.hide_shell();
            return false;
        }
        let Some(shell) = self.shell.shell.as_mut() else {
            return false;
        };
        let page = isize::try_from(shell.size.0.saturating_sub(1).max(1)).unwrap_or(1);
        match (key.code, key.modifiers.contains(KeyModifiers::SHIFT)) {
            (KeyCode::PageUp, true) => shell.scroll(page),
            (KeyCode::PageDown, true) => shell.scroll(-page),
            _ => {
                // Typing is at the end, as in every terminal.
                shell.scroll(isize::MIN);
                let bytes = key_bytes(key, shell.screen().application_cursor());
                if !bytes.is_empty() {
                    shell.write(&bytes);
                }
            }
        }
        false
    }

    /// Pasted text while the popup is shown.
    pub(crate) fn paste_shell(&mut self, text: &str) {
        if let Some(shell) = self.shell.shell.as_mut() {
            shell.scroll(isize::MIN);
            let bytes = paste_bytes(text, shell.screen().bracketed_paste());
            shell.write(&bytes);
        }
    }

    /// The mouse while the popup is shown. The wheel scrolls back what
    /// the shell printed; in a program that has the whole screen (`vim`,
    /// `less`) it is the arrow keys, as terminals do it. The title moves
    /// the popup, its borders resize it, its buttons hide it, change its
    /// size and end the shell; a click beside the popup hides it. Nothing
    /// of the mouse reaches the shell or the view behind.
    // ponytail: no clicks for programs that ask for the mouse, no
    // selection; the terminal's own selection (often with Shift) works.
    pub(crate) fn shell_mouse(&mut self, mouse: MouseEvent) {
        let (Some(area), Some(popup)) = (Self::screen_area(), self.shell_popup_rect()) else {
            return;
        };
        match mouse.kind {
            MouseEventKind::ScrollUp => self.shell_wheel(WHEEL_ROWS as isize, KeyCode::Up),
            MouseEventKind::ScrollDown => self.shell_wheel(-(WHEEL_ROWS as isize), KeyCode::Down),
            MouseEventKind::Down(_) if !Self::rect_contains(popup, mouse.column, mouse.row) => self.hide_shell(),
            MouseEventKind::Down(MouseButton::Left) => self.shell_click(popup, mouse.column, mouse.row),
            MouseEventKind::Drag(MouseButton::Left) => self.shell_drag(area, popup, mouse.column, mouse.row),
            MouseEventKind::Up(_) => self.shell.held = None,
            _ => {}
        }
    }

    fn shell_wheel(&mut self, rows: isize, arrow: KeyCode) {
        let Some(shell) = self.shell.shell.as_mut() else {
            return;
        };
        match shell.screen().alternate_screen() {
            true => {
                let bytes = key_bytes(KeyEvent::new(arrow, KeyModifiers::NONE), shell.screen().application_cursor());
                shell.write(&bytes.repeat(WHEEL_ROWS));
            }
            false => shell.scroll(rows),
        }
    }

    /// The left button went down on the popup.
    fn shell_click(&mut self, popup: Rect, column: u16, row: u16) {
        let button = crate::app::layout::shell_button_at(popup, column, row);
        let now = Instant::now();
        let again = (self.shell.title_clicked.take())
            .is_some_and(|last| now.duration_since(last) <= crate::app::input::mouse::DOUBLE_CLICK_INTERVAL);
        match button {
            Some(Button::Hide) => self.hide_shell(),
            Some(Button::Size) => self.next_shell_size(),
            Some(Button::End) => self.close_shell(),
            None => {
                let held = held_at(popup, column, row);
                match held {
                    Some(Held::Title(_)) if again => return self.next_shell_size(),
                    Some(Held::Title(_)) => self.shell.title_clicked = Some(now),
                    _ => {}
                }
                self.shell.held = held;
            }
        }
    }

    /// The mouse moved with the left button down: the popup follows with
    /// what is held of it, and is from then on of size `Normal`.
    fn shell_drag(&mut self, area: Rect, popup: Rect, column: u16, row: u16) {
        let Some(held) = self.shell.held else {
            return;
        };
        let (smallest_width, smallest_height) = (SMALLEST.1 + 2, SMALLEST.0 + 2);
        let moved = match held {
            Held::Title(grip) => {
                let x = column.saturating_sub(grip).min(area.right().saturating_sub(popup.width));
                let y = row.min(area.bottom().saturating_sub(popup.height));
                Rect::new(x, y, popup.width, popup.height)
            }
            Held::Borders(left, right, top, bottom) => {
                let (mut x, mut y, mut far, mut low) = (popup.x, popup.y, popup.right(), popup.bottom());
                if left {
                    x = column.min(far.saturating_sub(smallest_width));
                }
                if right {
                    far = (column + 1).max(x + smallest_width);
                }
                if top {
                    y = row.min(low.saturating_sub(smallest_height));
                }
                if bottom {
                    low = (row + 1).max(y + smallest_height);
                }
                Rect::new(x, y, far - x, low - y)
            }
        };
        self.shell.size = PopupSize::Normal;
        // `shell_popup_rect_in` keeps it on the screen.
        self.shell.placed = Some(moved);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::features::commit_list::testing::{app_with, linear};
    use std::path::PathBuf;
    #[cfg(unix)]
    use std::time::{Duration, Instant};

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    fn press(app: &mut App, code: KeyCode) -> bool {
        app.process_key(key(code, KeyModifiers::NONE))
    }

    #[cfg(unix)]
    fn type_text(app: &mut App, text: &str) {
        for letter in text.chars() {
            press(app, KeyCode::Char(letter));
        }
    }

    /// An app on a folder of its own, with a screen for the popup.
    fn app(name: &str) -> (App, PathBuf) {
        let dir = std::env::temp_dir().join(format!("ghh-shell-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = app_with(linear(5), name);
        app.repo_path = dir.clone();
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 100, 40))));
        (app, dir)
    }

    #[cfg(unix)]
    fn text(app: &App) -> String {
        app.shell.shell.as_ref().map(|shell| shell.screen().contents()).unwrap_or_default()
    }

    /// Turn the loop until `done` holds.
    #[cfg(unix)]
    fn wait(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
        let started = Instant::now();
        while !done(app) {
            assert!(started.elapsed() < Duration::from_secs(10), "{what}: not seen in\n{}", text(app));
            app.poll_shell();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn keys_become_what_a_terminal_sends() {
        let plain = |code| key_bytes(key(code, KeyModifiers::NONE), false);
        assert_eq!(plain(KeyCode::Char('a')), b"a");
        assert_eq!(plain(KeyCode::Char('ž')), "ž".as_bytes());
        assert_eq!(plain(KeyCode::Enter), b"\r");
        assert_eq!(plain(KeyCode::Backspace), b"\x7f");
        assert_eq!(plain(KeyCode::Esc), b"\x1b");
        assert_eq!(plain(KeyCode::Up), b"\x1b[A");
        assert_eq!(plain(KeyCode::Delete), b"\x1b[3~");
        assert_eq!(plain(KeyCode::F(1)), b"\x1bOP");
        assert_eq!(plain(KeyCode::F(5)), b"\x1b[15~");
        assert_eq!(plain(KeyCode::F(12)), b"\x1b[24~");
        assert_eq!(plain(KeyCode::CapsLock), b"");
        // A program that asked for the other arrows gets them.
        assert_eq!(key_bytes(key(KeyCode::Up, KeyModifiers::NONE), true), b"\x1bOA");
        let control = |code| key_bytes(key(code, KeyModifiers::CONTROL), true);
        assert_eq!(control(KeyCode::Char('c')), [3]);
        assert_eq!(control(KeyCode::Char('D')), [4]);
        assert_eq!(control(KeyCode::Char(' ')), [0]);
        assert_eq!(control(KeyCode::Char('[')), [0x1b]);
        // The modifier goes into the sequence, also for the other arrows.
        assert_eq!(control(KeyCode::Right), b"\x1b[1;5C");
        assert_eq!(control(KeyCode::Delete), b"\x1b[3;5~");
        assert_eq!(key_bytes(key(KeyCode::Char('b'), KeyModifiers::ALT), false), b"\x1bb");
        assert_eq!(key_bytes(key(KeyCode::Enter, KeyModifiers::ALT), false), b"\x1b\r");
        assert_eq!(key_bytes(key(KeyCode::Left, KeyModifiers::SHIFT | KeyModifiers::ALT), false), b"\x1b[1;4D");
        assert_eq!(key_bytes(key(KeyCode::F(2), KeyModifiers::SHIFT), false), b"\x1b[1;2Q");
    }

    #[test]
    fn pasted_lines_end_as_enter_and_are_marked_when_asked_for() {
        assert_eq!(paste_bytes("a\nb\r\nc", false), b"a\rb\rc");
        assert_eq!(paste_bytes("a\nb", true), b"\x1b[200~a\rb\x1b[201~");
    }

    #[test]
    fn the_hide_key_is_ctrl_backslash_in_both_forms() {
        assert!(hides(key(KeyCode::Char('\\'), KeyModifiers::CONTROL)));
        assert!(hides(key(KeyCode::Char('4'), KeyModifiers::CONTROL)));
        assert!(!hides(key(KeyCode::Char('\\'), KeyModifiers::NONE)));
        assert!(!hides(key(KeyCode::Char('c'), KeyModifiers::CONTROL)));
    }

    #[cfg(unix)]
    #[test]
    fn the_shell_runs_what_is_typed_in_the_folder_of_the_repository() {
        let (mut app, dir) = app("runs");
        std::fs::write(dir.join("seen-by-ls.txt"), "").unwrap();
        assert!(!app.shell_shown());
        press(&mut app, KeyCode::Char('!'));
        assert!(app.shell_shown());
        // `q` is a letter for the shell, not the end of ghh.
        assert!(!press(&mut app, KeyCode::Char('q')));
        press(&mut app, KeyCode::Backspace);
        type_text(&mut app, "ls; echo sum-$((20 + 22)) $GHH_HASH");
        press(&mut app, KeyCode::Enter);
        wait(&mut app, "the output", |app| text(app).contains("sum-42"));
        assert!(text(&app).contains("seen-by-ls.txt"), "{}", text(&app));
        let hash = app.selected_commit().map(|commit| commit.hash.clone()).unwrap();
        assert!(text(&app).contains(&format!("sum-42 {hash}")), "{}", text(&app));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn hidden_the_shell_lives_on_and_exit_ends_it() {
        let (mut app, dir) = app("hidden");
        press(&mut app, KeyCode::Char('!'));
        type_text(&mut app, "kept=here");
        press(&mut app, KeyCode::Enter);
        app.process_key(key(KeyCode::Char('\\'), KeyModifiers::CONTROL));
        assert!(!app.shell_shown());
        assert!(app.shell.shell.is_some(), "hidden, not ended");
        // The keys are the view's again.
        let before = app.selected_commit().map(|commit| commit.hash.clone());
        press(&mut app, KeyCode::Char('j'));
        assert_ne!(app.selected_commit().map(|commit| commit.hash.clone()), before);
        // The same shell comes back: it still knows its variable.
        press(&mut app, KeyCode::Char('!'));
        assert!(app.shell_shown());
        type_text(&mut app, "echo it-is-$kept");
        press(&mut app, KeyCode::Enter);
        wait(&mut app, "the variable", |app| text(app).contains("it-is-here"));
        type_text(&mut app, "exit");
        press(&mut app, KeyCode::Enter);
        wait(&mut app, "the end of the shell", |app| app.shell.shell.is_none());
        assert!(!app.shell_shown());
        assert_eq!(app.status_message.as_deref(), Some("The shell has ended."));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Ticket G-0056. The switch itself is `switch_repository`
    /// (`main.rs`), which does what is done here by hand: `leave`, the
    /// other folder, `enter`.
    #[cfg(unix)]
    #[test]
    fn every_repository_keeps_its_own_shell() {
        let (mut app, one) = app("kept-one");
        let two = one.with_file_name(format!("ghh-shell-kept-two-{}", std::process::id()));
        std::fs::create_dir_all(&two).unwrap();
        press(&mut app, KeyCode::Char('!'));
        type_text(&mut app, "echo first-$((1 + 1)); (sleep 1; seq 1 200000; echo late-$((2 + 2))) &");
        press(&mut app, KeyCode::Enter);
        wait(&mut app, "the first shell", |app| text(app).contains("first-2"));

        // To the second repository: no shell there, the first one lives.
        app.shell.leave(one.clone());
        app.repo_path = two.clone();
        app.shell.enter(&two);
        assert!(!app.shell_shown() && app.shell.shell.is_none());
        assert!(app.shell.count_for(&one, false) == 1 && app.shell.count_for(&two, true) == 0);
        press(&mut app, KeyCode::Char('!'));
        type_text(&mut app, "pwd");
        press(&mut app, KeyCode::Enter);
        let folder = two.file_name().unwrap().to_string_lossy().into_owned();
        wait(&mut app, "the second shell", |app| text(app).contains(&folder));
        assert!(!text(&app).contains("first-2"), "{}", text(&app));
        assert!(app.shell.count_for(&two, true) == 1);
        // What the first one prints meanwhile is read: far more than
        // the pipe and the channel hold, so unread it would never end.
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(10) {
            app.poll_shell();
            std::thread::sleep(Duration::from_millis(2));
            let kept = app.shell.kept[&one].screen().contents();
            if kept.contains("late-4") {
                break;
            }
        }
        assert!(app.shell.kept[&one].screen().contents().contains("late-4"));

        // Back: the first shell as it was left, hidden until `!`.
        app.shell.leave(two.clone());
        app.repo_path = one.clone();
        app.shell.enter(&one);
        assert!(!app.shell_shown() && app.shell.shell.is_some());
        press(&mut app, KeyCode::Char('!'));
        assert!(text(&app).contains("late-4"), "{}", text(&app));
        // A kept shell that ends by itself is forgotten.
        type_text(&mut app, "sleep 0.3; exit");
        press(&mut app, KeyCode::Enter);
        app.shell.leave(one.clone());
        assert!(app.shell.count_for(&one, false) == 1);
        wait(&mut app, "the end of the kept one", |app| app.shell.count_for(&one, false) == 0);
        for dir in [one, two] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn the_question_for_the_cursor_is_found_also_cut_in_pieces() {
        let count = |pieces: &[&[u8]]| {
            let mut seen = 0;
            pieces.iter().map(|piece| cursor_questions(&mut seen, piece)).sum::<usize>()
        };
        assert_eq!(count(&[b"a\x1b[6nb"]), 1);
        assert_eq!(count(&[b"\x1b[", b"6n"]), 1);
        assert_eq!(count(&[b"\x1b", b"[", b"6", b"n"]), 1);
        assert_eq!(count(&[b"\x1b[6n\x1b[6n", b"\x1b[6", b"n"]), 3);
        // Another sequence, and one that starts inside a broken one.
        assert_eq!(count(&[b"\x1b[6m", b"n", b"\x1b[2J"]), 0);
        assert_eq!(count(&[b"\x1b[\x1b[6n"]), 1);
    }

    /// A program asks where the cursor is: it is answered, as a terminal
    /// does. The console of Windows prints nothing before that.
    #[cfg(unix)]
    #[test]
    fn the_question_for_the_cursor_is_answered() {
        let (mut app, dir) = app("cursor");
        press(&mut app, KeyCode::Char('!'));
        // The answer has no line end: Enter gives `read` one.
        type_text(&mut app, r#"printf '\033[6n'; read answer; echo "got ${#answer}""#);
        press(&mut app, KeyCode::Enter);
        wait(&mut app, "the answer", |app| text(app).contains("R"));
        press(&mut app, KeyCode::Enter);
        wait(&mut app, "its length", |app| text(app).contains("\ngot "));
        assert!(!text(&app).contains("\ngot 0"), "{}", text(&app));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn the_shell_is_told_the_size_of_its_popup_and_scrolls_back() {
        let (mut app, dir) = app("size");
        press(&mut app, KeyCode::Char('!'));
        let inner = app.shell_inner_rect().unwrap();
        type_text(&mut app, "stty size; seq 1 200");
        press(&mut app, KeyCode::Enter);
        wait(&mut app, "the size", |app| text(app).contains("\n200\n"));
        assert_eq!(app.shell.shell.as_ref().unwrap().size, (inner.height, inner.width));
        // A smaller screen: the shell hears of it.
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 60, 20))));
        let smaller = app.shell_inner_rect().unwrap();
        type_text(&mut app, "stty size");
        press(&mut app, KeyCode::Enter);
        let said = format!("{} {}", smaller.height, smaller.width);
        wait(&mut app, "the new size", |app| text(app).contains(&said));
        // Shift+PageUp goes back, a typed key returns to the end.
        app.process_key(key(KeyCode::PageUp, KeyModifiers::SHIFT));
        assert_eq!(app.shell.shell.as_ref().unwrap().scrolled(), usize::from(smaller.height) - 1);
        app.shell_mouse(MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: 5,
            row: 5,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.shell.shell.as_ref().unwrap().scrolled(), usize::from(smaller.height) - 1 + WHEEL_ROWS);
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(app.shell.shell.as_ref().unwrap().scrolled(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_window_with_no_room_does_not_end_ghh() {
        let (mut app, dir) = app("tiny");
        // No size at all, as without a terminal (`script`, a pipe).
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 0, 0))));
        press(&mut app, KeyCode::Char('!'));
        assert_eq!(app.shell.shell.as_ref().unwrap().size, SMALLEST);
        // Lines that wrap and scroll: where `vt100` fell over on one row.
        type_text(&mut app, "seq 1 30; echo long-long-long-long-long-long-long-long-end");
        press(&mut app, KeyCode::Enter);
        wait(&mut app, "the wrapped line", |app| text(app).replace('\n', "").contains("long-end"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    fn mouse(app: &mut App, kind: MouseEventKind, column: u16, row: u16) {
        app.handle_mouse(MouseEvent { kind, column, row, modifiers: KeyModifiers::NONE });
    }

    #[cfg(unix)]
    const LEFT_DOWN: MouseEventKind = MouseEventKind::Down(MouseButton::Left);
    #[cfg(unix)]
    const LEFT_DRAG: MouseEventKind = MouseEventKind::Drag(MouseButton::Left);
    #[cfg(unix)]
    const LEFT_UP: MouseEventKind = MouseEventKind::Up(MouseButton::Left);

    #[cfg(unix)]
    #[test]
    fn the_mouse_moves_resizes_and_hides_the_popup() {
        let (mut app, dir) = app("window");
        press(&mut app, KeyCode::Char('!'));
        let first = app.shell_popup_rect().unwrap();
        // The title: the popup goes where the mouse goes, and stays on
        // the screen.
        mouse(&mut app, LEFT_DOWN, first.x + 10, first.y);
        mouse(&mut app, LEFT_DRAG, first.x + 8, first.y + 1);
        mouse(&mut app, LEFT_UP, first.x + 8, first.y + 1);
        let moved = app.shell_popup_rect().unwrap();
        assert_eq!((moved.x, moved.y, moved.width, moved.height), (first.x - 2, first.y + 1, first.width, first.height));
        // The right border and the bottom one, by the corner.
        mouse(&mut app, LEFT_DOWN, moved.right() - 1, moved.bottom() - 1);
        mouse(&mut app, LEFT_DRAG, moved.right() - 21, moved.bottom() - 11);
        mouse(&mut app, LEFT_UP, 0, 0);
        let smaller = app.shell_popup_rect().unwrap();
        assert_eq!((smaller.x, smaller.y), (moved.x, moved.y));
        assert_eq!((smaller.width, smaller.height), (moved.width - 20, moved.height - 10));
        // The shell hears of its new size.
        app.poll_shell();
        assert_eq!(app.shell.shell.as_ref().unwrap().size, (smaller.height - 2, smaller.width - 2));
        // The left border; never under the smallest size.
        mouse(&mut app, LEFT_DOWN, smaller.x, smaller.y + 3);
        mouse(&mut app, LEFT_DRAG, 99, smaller.y + 3);
        mouse(&mut app, LEFT_UP, 0, 0);
        let smallest = app.shell_popup_rect().unwrap();
        assert_eq!((smallest.right(), smallest.width), (smaller.right(), SMALLEST.1 + 2));
        // Every corner resizes, also the upper ones and also the cell
        // beside the corner; the opposite corner stays where it is.
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 100, 40))));
        app.shell.placed = Some(Rect::new(20, 10, 40, 16));
        for (grab, to, expected) in [
            ((20, 10), (15, 8), Rect::new(15, 8, 45, 18)),
            ((58, 8), (64, 5), Rect::new(15, 5, 50, 21)),
            ((15, 25), (10, 30), Rect::new(10, 5, 55, 26)),
            // The cell beside the corner: the corner comes to the mouse.
            ((63, 30), (70, 33), Rect::new(10, 5, 61, 29)),
            // The side border, one row above the lower corner.
            ((70, 32), (60, 25), Rect::new(10, 5, 51, 21)),
        ] {
            mouse(&mut app, LEFT_DOWN, grab.0, grab.1);
            mouse(&mut app, LEFT_DRAG, to.0, to.1);
            mouse(&mut app, LEFT_UP, to.0, to.1);
            assert_eq!(app.shell_popup_rect().unwrap(), expected, "from {grab:?} to {to:?}");
        }
        // Between the upper corners the title still moves it.
        mouse(&mut app, LEFT_DOWN, 30, 5);
        mouse(&mut app, LEFT_DRAG, 32, 7);
        mouse(&mut app, LEFT_UP, 32, 7);
        assert_eq!(app.shell_popup_rect().unwrap(), Rect::new(12, 7, 51, 21));
        app.shell.placed = Some(smallest);
        // A click beside the popup hides it; the shell lives, and comes
        // back where it was.
        mouse(&mut app, LEFT_DOWN, 0, 39);
        assert!(!app.shell_shown() && app.shell.shell.is_some());
        // Hidden, the mouse is the view's again; the mark on the status
        // row shows the shell.
        let mark = crate::app::layout::shell_mark_rect_in(Rect::new(0, 0, 100, 40));
        mouse(&mut app, LEFT_DOWN, mark.x + 1, mark.y);
        assert!(app.shell_shown());
        assert_eq!(app.shell_popup_rect().unwrap(), smallest);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn the_buttons_hide_change_the_size_and_end_the_shell() {
        use crate::app::layout::{shell_buttons_in, shell_popup_rect_in};
        let (mut app, dir) = app("buttons");
        let screen = Rect::new(0, 0, 100, 40);
        press(&mut app, KeyCode::Char('!'));
        let normal = app.shell_popup_rect().unwrap();
        let button = |app: &App, which: usize| {
            let rect = shell_buttons_in(app.shell_popup_rect().unwrap()).unwrap()[which];
            (rect.x + 1, rect.y)
        };
        // `[+]`: the whole screen, the lower half, back.
        let (column, row) = button(&app, 1);
        mouse(&mut app, LEFT_DOWN, column, row);
        assert_eq!(app.shell_popup_rect().unwrap(), screen);
        let (column, row) = button(&app, 1);
        mouse(&mut app, LEFT_DOWN, column, row);
        assert_eq!(app.shell_popup_rect().unwrap(), Rect::new(0, 20, 100, 20));
        assert_eq!(shell_popup_rect_in(screen, PopupSize::Lower, None), Rect::new(0, 20, 100, 20));
        let (column, row) = button(&app, 1);
        mouse(&mut app, LEFT_DOWN, column, row);
        assert_eq!(app.shell_popup_rect().unwrap(), normal);
        // A double click on the title does the same.
        mouse(&mut app, LEFT_DOWN, normal.x + 5, normal.y);
        mouse(&mut app, LEFT_UP, normal.x + 5, normal.y);
        mouse(&mut app, LEFT_DOWN, normal.x + 5, normal.y);
        assert_eq!(app.shell.size, PopupSize::Whole);
        // `[-]` hides.
        let (column, row) = button(&app, 0);
        mouse(&mut app, LEFT_DOWN, column, row);
        assert!(!app.shell_shown() && app.shell.shell.is_some());
        press(&mut app, KeyCode::Char('!'));
        // `[x]`: asked, Yes selected. At the prompt nothing is said of
        // a program.
        wait(&mut app, "the prompt", |app| !app.shell.shell.as_ref().is_some_and(Shell::busy));
        let (column, row) = button(&app, 2);
        mouse(&mut app, LEFT_DOWN, column, row);
        assert_eq!(*app.mode(), Mode::Confirm(ConfirmAction::EndShell { busy: false }, true));
        // No: the shell is as it was, and has the keys again.
        press(&mut app, KeyCode::Char('n'));
        assert!(app.shell_has_input());
        // With a program running the question says so.
        type_text(&mut app, "sleep 30");
        press(&mut app, KeyCode::Enter);
        wait(&mut app, "the program", |app| app.shell.shell.as_ref().is_some_and(Shell::busy));
        mouse(&mut app, LEFT_DOWN, column, row);
        assert_eq!(*app.mode(), Mode::Confirm(ConfirmAction::EndShell { busy: true }, true));
        // The question has the mouse: a click on No closes it, one
        // beside the shell's popup would not hide the shell meanwhile.
        let (_, _, no) = app.confirm_popup_button_rects().unwrap();
        mouse(&mut app, LEFT_DOWN, no.x + 1, no.y);
        assert!(app.shell_has_input());
        // Enter takes Yes: the shell ends, its program with it.
        mouse(&mut app, LEFT_DOWN, column, row);
        assert!(!press(&mut app, KeyCode::Enter), "ends the shell, not ghh");
        assert!(app.shell.shell.is_none() && !app.shell_shown());
        assert!(matches!(app.mode(), Mode::Normal));
        assert_eq!(app.status_message.as_deref(), Some("The shell has ended."));
        // The size is kept for the next shell.
        assert_eq!(app.shell.size, PopupSize::Whole);
        // A shell that ends by itself takes its question with it.
        press(&mut app, KeyCode::Char('!'));
        let (column, row) = button(&app, 2);
        mouse(&mut app, LEFT_DOWN, column, row);
        assert!(matches!(app.mode(), Mode::Confirm(..)));
        app.end_shell();
        assert!(matches!(app.mode(), Mode::Normal));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_popup_or_a_typed_text_keeps_the_key() {
        let (mut app, dir) = app("typed");
        // Help open: `!` is not the shell's.
        press(&mut app, KeyCode::Char('h'));
        press(&mut app, KeyCode::Char('!'));
        assert!(!app.shell_shown());
        let _ = std::fs::remove_dir_all(dir);
    }
}

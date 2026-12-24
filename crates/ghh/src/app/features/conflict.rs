//! The conflict editor (`Mode::Conflict`): `Enter` on a file in conflict
//! in staging. Ours and theirs beside each other with the result below,
//! or, where that is too narrow, the sides under each other in one pane.
//!
//! The file on disk always holds what the result shows: every choice is
//! written at once, a conflict without one keeps git's markers. So leaving
//! at any moment loses nothing, and an editor can go on from there.
//!
//! Ticket G-0052.

use crate::app::App;
use crate::app::editor::MultilineEditor;
use crate::app::editor::keys::{EditorKeyOutcome, handle_editor_key};
use crate::app::features::ref_actions::{ChoiceAction, RefChoice, option};
use crate::app::layout::conflict_regions_in;
use crate::app::models::{ConfirmAction, ContextMenuAction, Mode};
use crate::git::{self, Conflict, ConflictKind, Explain, Part, Side, Sides};
use crate::ui::helpers::truncate;
use crate::ui::screens::diff::sanitize_diff_line;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use std::path::Path;

/// What was chosen for a conflict.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Answer {
    /// The sides taken, in this order.
    pub taken: Vec<Side>,
    /// The text typed for it; it stands in place of the sides.
    pub edited: Option<Vec<u8>>,
}

impl Answer {
    pub fn open(&self) -> bool {
        self.taken.is_empty() && self.edited.is_none()
    }

    /// The lines that stand for `conflict` in the file. Nothing chosen:
    /// the block with its markers.
    fn bytes(&self, conflict: &Conflict) -> Vec<u8> {
        match &self.edited {
            Some(text) => text.clone(),
            None if self.taken.is_empty() => conflict.raw.clone(),
            None => sides_joined(conflict, &self.taken),
        }
    }

    /// Where the result comes from: `theirs`, `ours, then theirs`.
    fn words(&self) -> String {
        match (&self.edited, &self.taken[..]) {
            (Some(text), _) if text.is_empty() => "edited: nothing stays".into(),
            (Some(_), _) => "edited".into(),
            (None, []) => "nothing taken yet".into(),
            (None, [side]) => format!("from {}", side.word()),
            (None, sides) => sides.iter().map(|side| side.word()).collect::<Vec<_>>().join(", then "),
        }
    }
}

/// The lines of the `sides` one after the other.
fn sides_joined(conflict: &Conflict, sides: &[Side]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for side in sides {
        // The last line of a file can be without its end.
        if !bytes.is_empty() && !bytes.ends_with(b"\n") {
            bytes.push(b'\n');
        }
        bytes.extend_from_slice(conflict.side(*side));
    }
    bytes
}

/// What a row of a pane is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    /// A line both sides have.
    Shared,
    /// A line of a side.
    Side(Side),
    /// A line of what was chosen.
    Result,
    /// "nothing taken yet".
    Open,
    /// The line over a side or the result in the single pane.
    Head(Option<Side>),
    /// The line under a conflict in the single pane.
    Foot,
    /// Fills up: another pane has more lines here.
    Empty,
}

/// A row of a pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub kind: RowKind,
    /// Its line in the version the pane shows; the result counts as the
    /// file on disk does, markers included.
    pub number: Option<usize>,
    pub text: String,
    /// The conflict it belongs to.
    pub conflict: Option<usize>,
}

/// The rows of each pane, made anew when a choice changes.
#[derive(Default)]
pub struct Rows {
    /// The three panes of the wide screen. They have the same number of
    /// rows, so one scroll position holds for all.
    pub ours: Vec<Row>,
    pub theirs: Vec<Row>,
    pub result: Vec<Row>,
    /// The one pane of the narrow screen.
    pub one: Vec<Row>,
}

/// A diff that explains the conflict, over the panes until Esc.
pub struct Explained {
    pub title: String,
    pub lines: Vec<String>,
    pub scroll: usize,
}

/// The open file.
pub struct ConflictView {
    pub path: String,
    pub sides: Sides,
    pub parts: Vec<Part>,
    /// One for each conflict of `parts`.
    pub answers: Vec<Answer>,
    /// The conflict and the side the keys act on.
    pub current: usize,
    pub side: Side,
    pub rows: Rows,
    /// First row shown. May point past the end: drawing stops it.
    pub scroll: usize,
    /// Columns cut off at the left; drawing stops it at the longest line.
    pub shift: usize,
    pub explained: Option<Explained>,
    /// The choices before each change, newest last.
    undo: Vec<(usize, Answer)>,
    /// What the file holds, as it was last read or written here.
    disk: Vec<u8>,
    /// Size and time of the file then: a change outside is seen by it.
    stamp: Option<(u64, std::time::SystemTime)>,
    /// The panes beside each other or not, and their rows, when it was
    /// last drawn.
    drawn_size: Option<(bool, usize)>,
}

/// What a question about a file in conflict asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum ConflictAsk {
    /// No conflict is left in the open file: mark it resolved.
    Resolved,
    /// Close the editor of a conflict without its text.
    DropEdit,
    /// The whole file from this side, and resolved with it.
    TakeWhole { path: String, side: Side },
    /// The conflicts as git left them, whatever was done since.
    StartOver,
    /// `Space` in staging on a file that still has markers.
    StageWithMarkers { path: String },
}

/// An entry of the menu that has no key.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ConflictEntry {
    Explain(Explain),
    Editor,
    TakeWhole(Side),
    StartOver,
}

impl ConflictEntry {
    pub fn label(self) -> &'static str {
        match self {
            Self::Explain(Explain::Changed(Side::Ours)) => "What ours changed",
            Self::Explain(Explain::Changed(Side::Theirs)) => "What theirs changed",
            Self::Explain(Explain::ResultAgainst(Side::Ours)) => "The result against ours",
            Self::Explain(Explain::ResultAgainst(Side::Theirs)) => "The result against theirs",
            Self::Explain(Explain::Commits(Side::Ours)) => "Commits behind ours",
            Self::Explain(Explain::Commits(Side::Theirs)) => "Commits behind theirs",
            Self::Editor => "Open in editor",
            Self::TakeWhole(Side::Ours) => "Take the whole file from ours\u{2026}",
            Self::TakeWhole(Side::Theirs) => "Take the whole file from theirs\u{2026}",
            Self::StartOver => "Start over\u{2026}",
        }
    }

    pub fn section(self) -> &'static str {
        match self {
            Self::Explain(_) => "show",
            Self::Editor => "file",
            Self::TakeWhole(_) | Self::StartOver => "drops what was chosen",
        }
    }

    /// Drawn as DANGER; it asks first.
    pub fn drops_choices(self) -> bool {
        matches!(self, Self::TakeWhole(_) | Self::StartOver)
    }
}

/// Size and time of the file.
fn stamp_of(repo: &Path, path: &str) -> Option<(u64, std::time::SystemTime)> {
    let meta = std::fs::metadata(git::worktree_root(repo)?.join(path)).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

/// The lines of `bytes` as the panes show them.
fn lines_of(bytes: &[u8]) -> Vec<String> {
    (bytes.split_inclusive(|byte| *byte == b'\n'))
        .map(|line| {
            let line = line.strip_suffix(b"\n").unwrap_or(line);
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            sanitize_diff_line(&String::from_utf8_lossy(line))
        })
        .collect()
}

fn files_words(count: usize) -> String {
    match count {
        1 => "1 more file is in conflict".into(),
        count => format!("{count} more files are in conflict"),
    }
}

impl ConflictView {
    fn read(repo: &Path, path: &str) -> git::Result<Self> {
        let stamp = stamp_of(repo, path);
        let (disk, parts) = git::load_conflicts(repo, path)?;
        let first = parts.iter().find_map(|part| match part {
            Part::Conflict(conflict) => Some(&conflict.labels),
            Part::Text(_) => None,
        });
        let sides = git::conflict_sides(repo, first);
        let count = parts.iter().filter(|part| matches!(part, Part::Conflict(_))).count();
        let mut view = Self {
            path: path.to_string(),
            sides,
            parts,
            answers: vec![Answer::default(); count],
            current: 0,
            side: Side::Ours,
            rows: Rows::default(),
            scroll: 0,
            shift: 0,
            explained: None,
            undo: Vec::new(),
            disk,
            stamp,
            drawn_size: None,
        };
        view.make_rows();
        Ok(view)
    }

    /// Columns before the text of a row: the line number, a blank, a bar
    /// and a sign.
    pub fn gutter(&self) -> u16 {
        let lines = [&self.rows.ours, &self.rows.theirs, &self.rows.result, &self.rows.one];
        let last = lines.iter().filter_map(|rows| rows.iter().rev().find_map(|row| row.number)).max();
        last.unwrap_or(1).to_string().len().max(3) as u16 + 3
    }

    /// Conflicts nothing was chosen for yet.
    pub fn left(&self) -> usize {
        self.answers.iter().filter(|answer| answer.open()).count()
    }

    fn conflict(&self, at: usize) -> Option<&Conflict> {
        let conflicts = self.parts.iter().filter_map(|part| match part {
            Part::Conflict(conflict) => Some(conflict),
            Part::Text(_) => None,
        });
        conflicts.into_iter().nth(at)
    }

    /// The file with the choices in it.
    fn bytes(&self) -> Vec<u8> {
        let mut answers = self.answers.iter();
        let mut bytes = Vec::with_capacity(self.disk.len());
        for part in &self.parts {
            match part {
                Part::Text(text) => bytes.extend_from_slice(text),
                Part::Conflict(conflict) => {
                    let answer = answers.next().map_or_else(|| conflict.raw.clone(), |answer| answer.bytes(conflict));
                    bytes.extend(answer);
                }
            }
        }
        bytes
    }

    fn make_rows(&mut self) {
        let mut rows = Rows::default();
        // The next line number of ours, theirs and the result.
        let mut at = [1usize; 3];
        let mut index = 0;
        let mut answers = self.answers.iter();
        for part in &self.parts {
            let conflict = match part {
                Part::Text(text) => {
                    for text in lines_of(text) {
                        let row = |number: usize| Row {
                            kind: RowKind::Shared,
                            number: Some(number),
                            text: text.clone(),
                            conflict: None,
                        };
                        rows.ours.push(row(at[0]));
                        rows.theirs.push(row(at[1]));
                        rows.result.push(row(at[2]));
                        rows.one.push(row(at[2]));
                        at.iter_mut().for_each(|number| *number += 1);
                    }
                    continue;
                }
                Part::Conflict(conflict) => conflict,
            };
            let Some(answer) = answers.next() else {
                continue;
            };
            let row = |kind, number, text| Row { kind, number, text, conflict: Some(index) };
            let numbered = |kind, bytes: &[u8], next: &mut usize| -> Vec<Row> {
                let first = *next;
                let lines = lines_of(bytes);
                *next += lines.len();
                (lines.into_iter().enumerate()).map(|(n, text)| row(kind, Some(first + n), text)).collect()
            };
            let ours = numbered(RowKind::Side(Side::Ours), &conflict.ours, &mut at[0]);
            let theirs = numbered(RowKind::Side(Side::Theirs), &conflict.theirs, &mut at[1]);
            let result = match answer.open() {
                true => {
                    at[2] += lines_of(&conflict.raw).len();
                    vec![row(RowKind::Open, None, format!(" conflict {}: nothing taken yet (Space takes a side)", index + 1))]
                }
                false => numbered(RowKind::Result, &answer.bytes(conflict), &mut at[2]),
            };

            rows.one.push(row(RowKind::Head(Some(Side::Ours)), None, self.side_title(Side::Ours, answer)));
            rows.one.extend(ours.iter().cloned());
            rows.one.push(row(RowKind::Head(Some(Side::Theirs)), None, self.side_title(Side::Theirs, answer)));
            rows.one.extend(theirs.iter().cloned());
            if !answer.open() {
                rows.one.push(row(RowKind::Head(None), None, format!("result  {}", answer.words())));
                rows.one.extend(result.iter().cloned());
            }
            rows.one.push(row(RowKind::Foot, None, String::new()));

            // At least one row: an empty side can be chosen too.
            let height = ours.len().max(theirs.len()).max(result.len()).max(1);
            for (pane, mut lines) in [(&mut rows.ours, ours), (&mut rows.theirs, theirs), (&mut rows.result, result)] {
                lines.resize_with(height, || row(RowKind::Empty, None, String::new()));
                pane.extend(lines);
            }
            index += 1;
        }
        self.rows = rows;
    }

    /// `ours    main   taken`.
    fn side_title(&self, side: Side, answer: &Answer) -> String {
        let taken = match answer.taken.iter().position(|taken| *taken == side) {
            Some(at) if answer.taken.len() > 1 => format!("  [taken, {}]", at + 1),
            Some(_) => "  [taken]".into(),
            None => String::new(),
        };
        format!("{:<6}  {}{taken}", side.word(), self.sides.name(side))
    }

    /// The choice for the current conflict, in words.
    pub fn answer_words(&self) -> String {
        self.answers.get(self.current).map(Answer::words).unwrap_or_default()
    }

    /// The current conflict has this side taken.
    pub fn takes(&self, side: Side) -> bool {
        self.answers.get(self.current).is_some_and(|answer| answer.edited.is_none() && answer.taken.contains(&side))
    }

    fn rows_of(&self, wide: bool) -> &[Row] {
        if wide { &self.rows.ours } else { &self.rows.one }
    }

    /// Scroll so that the current conflict, or in the single pane its
    /// current side, is on screen. One that is stays where it is.
    pub fn show_current(&mut self, wide: bool, height: usize) {
        let rows = self.rows_of(wide);
        let of_conflict = |row: &Row| row.conflict == Some(self.current);
        let (Some(first), Some(last)) = (rows.iter().position(of_conflict), rows.iter().rposition(of_conflict)) else {
            return;
        };
        let height = height.max(1);
        // Too long for the pane: in the single one the side counts.
        let (first, last) = match rows[first..=last].iter().position(|row| row.kind == RowKind::Head(Some(self.side))) {
            Some(head) if last - first >= height => {
                let head = first + head;
                let lines = rows[head + 1..=last].iter().take_while(|row| matches!(row.kind, RowKind::Side(_))).count();
                (head, head + lines)
            }
            _ => (first, last),
        };
        if first >= self.scroll && last < self.scroll + height {
            return;
        }
        // A few lines of what stands before it.
        self.scroll = first.saturating_sub(height.saturating_sub(last - first + 1).min(height / 4));
    }

    /// The last scroll position: the end of the file in the lowest pane.
    pub fn last_scroll(&self, wide: bool, height: usize) -> usize {
        self.rows_of(wide).len().saturating_sub(height)
    }
}

impl App {
    // ── App impl: open and close ────────────────

    /// The panes are beside each other, and the rows of text each has (of
    /// the lower one, which has no more than the upper ones).
    fn conflict_size(&self) -> (bool, usize) {
        let Some(area) = Self::screen_area() else {
            return (true, 10);
        };
        let (first, others) = conflict_regions_in(area);
        let pane = others.map_or(first, |(_, result)| result);
        (others.is_some(), usize::from(pane.height.saturating_sub(2)).max(1))
    }

    /// `Enter` on the row of a file in conflict: choose in its lines, or,
    /// where there are none to choose in, answer which file stays.
    pub(crate) fn open_conflict(&mut self, path: &str) {
        if self.index_busy() {
            return;
        }
        let repo = self.repo_path.clone();
        // The cursor of staging goes along: it is there after Esc.
        if let Some(staging) = self.staging.as_mut()
            && let Some(row) = staging.files.iter().position(|file| file.path == path)
        {
            let from = staging.list_state.selected().unwrap_or(0);
            staging.select_by(&repo, row as isize - from as isize);
        }
        let kind = match git::conflict_kind(&repo, path) {
            Ok(Some(kind)) => kind,
            Ok(None) => return self.refresh_staging(),
            Err(error) => return self.say_in_staging(format!("{path}: {error}")),
        };
        if kind != ConflictKind::Lines {
            return self.ask_whole_file(path, kind);
        }
        match ConflictView::read(&repo, path) {
            Ok(view) => {
                self.status_message = None;
                let nothing_left = view.answers.is_empty();
                self.conflict = Some(view);
                self.nav.push(Mode::Conflict);
                self.show_current_conflict();
                // Resolved in an editor: only the mark is missing.
                if nothing_left {
                    self.ask_resolved();
                }
            }
            Err(error) => self.say_in_staging(format!("{path}: {error}. Open it in your editor (. menu).")),
        }
    }

    fn close_conflict(&mut self) {
        self.conflict = None;
        self.nav.pop();
        self.refresh_staging();
    }

    fn show_current_conflict(&mut self) {
        let (wide, height) = self.conflict_size();
        if let Some(view) = self.conflict.as_mut() {
            view.drawn_size = Some((wide, height));
            view.show_current(wide, height);
        }
    }

    /// Before a frame: the window may have got another shape.
    pub(crate) fn conflict_follows_size(&mut self) {
        let (wide, height) = self.conflict_size();
        if self.conflict.as_ref().is_some_and(|view| view.drawn_size != Some((wide, height))) {
            self.show_current_conflict();
        }
        if let Some(view) = self.conflict.as_mut() {
            view.scroll = view.scroll.min(view.last_scroll(wide, height));
        }
    }

    // ── App impl: choices ────────────────

    /// Set the choice of conflict `at` and write the file. What was there
    /// before can be taken back with `U`, unless this is that.
    fn answer_conflict(&mut self, at: usize, answer: Answer, undoing: bool) -> bool {
        let repo = self.repo_path.clone();
        let Some(view) = self.conflict.as_mut() else {
            return false;
        };
        let Some(place) = view.answers.get_mut(at) else {
            return false;
        };
        let before = std::mem::replace(place, answer);
        let bytes = view.bytes();
        match git::write_conflict_file(&repo, &view.path, &view.disk, &bytes) {
            Ok(()) => {
                view.disk = bytes;
                view.stamp = stamp_of(&repo, &view.path);
                if !undoing {
                    view.undo.push((at, before));
                }
                view.make_rows();
                true
            }
            Err(git::Error::ChangedOutside(_)) => {
                view.answers[at] = before;
                self.read_conflict_again();
                false
            }
            Err(error) => {
                view.answers[at] = before;
                self.say_in_conflict(format!("Not written: {error}"));
                false
            }
        }
    }

    /// The file was changed by something else: what is there now counts.
    fn read_conflict_again(&mut self) {
        let Some((path, current, side)) =
            self.conflict.as_ref().map(|view| (view.path.clone(), view.current, view.side))
        else {
            return;
        };
        match ConflictView::read(&self.repo_path, &path) {
            Ok(mut view) => {
                view.current = current.min(view.answers.len().saturating_sub(1));
                view.side = side;
                self.conflict = Some(view);
                self.say_in_conflict(format!("{path} was changed outside ghh and read again"));
                self.show_current_conflict();
            }
            Err(error) => {
                self.close_conflict();
                self.say_in_staging(format!("{path} was changed outside ghh. {error}"));
            }
        }
    }

    /// Once per turn of the main loop: an editor may have saved the file.
    pub(crate) fn look_at_conflict_file(&mut self) {
        if matches!(self.mode(), Mode::Conflict)
            && let Some(view) = self.conflict.as_ref()
            && stamp_of(&self.repo_path, &view.path) != view.stamp
        {
            self.read_conflict_again();
        }
    }

    /// `Space`: take the side, or leave it out again.
    fn toggle_conflict_side(&mut self) {
        let Some(view) = self.conflict.as_ref() else {
            return;
        };
        let (at, side) = (view.current, view.side);
        let Some(mut answer) = view.answers.get(at).cloned() else {
            return;
        };
        let replaced = answer.edited.take().is_some();
        if replaced {
            answer.taken = vec![side];
        } else if let Some(taken) = answer.taken.iter().position(|taken| *taken == side) {
            answer.taken.remove(taken);
        } else {
            answer.taken.push(side);
        }
        let said = match (replaced, answer.taken.contains(&side)) {
            (true, _) => format!("Took {} in place of your text (U brings it back)", side.word()),
            (_, true) if answer.taken.len() > 1 => format!("Conflict {}: {}", at + 1, answer.words()),
            (_, true) => format!("Took {} for conflict {}", side.word(), at + 1),
            (_, false) => format!("Left out {} of conflict {}", side.word(), at + 1),
        };
        if self.answer_conflict(at, answer, false) {
            self.say_in_conflict(said);
            self.show_current_conflict();
        }
    }

    fn say_in_conflict(&mut self, said: String) {
        self.status_message = Some(said);
    }

    /// `U`: the choice before the last change.
    fn undo_conflict_choice(&mut self) {
        let Some((at, before)) = self.conflict.as_mut().and_then(|view| view.undo.pop()) else {
            return self.say_in_conflict("Nothing to take back in this file.".into());
        };
        let words = before.words();
        if !self.answer_conflict(at, before.clone(), true) {
            // Not written: it can still be taken back. A file that was
            // read again has none of it.
            if let Some(view) = self.conflict.as_mut().filter(|view| at < view.answers.len() && view.answers[at] != before) {
                let read_again = view.undo.is_empty() && view.answers.iter().all(Answer::open);
                if !read_again {
                    view.undo.push((at, before));
                }
            }
            return;
        }
        if let Some(view) = self.conflict.as_mut() {
            view.current = at;
        }
        self.say_in_conflict(format!("Taken back. Conflict {}: {words}", at + 1));
        self.show_current_conflict();
    }

    // ── App impl: edit the result ────────────────

    /// `Enter`: the text of the conflict in the message editor: what was
    /// chosen, or both sides when nothing was.
    fn edit_conflict(&mut self) {
        let Some(view) = self.conflict.as_mut() else {
            return;
        };
        let (Some(conflict), Some(answer)) = (view.conflict(view.current), view.answers.get(view.current)) else {
            return;
        };
        let bytes = match answer.open() {
            true => sides_joined(conflict, &[Side::Ours, Side::Theirs]),
            false => answer.bytes(conflict),
        };
        let Ok(text) = String::from_utf8(bytes) else {
            return self.say_in_conflict("Not UTF-8: only your editor can change this text (. menu).".into());
        };
        let mut editor = MultilineEditor::new(text.strip_suffix('\n').unwrap_or(&text));
        editor.insert_mode = true;
        editor.move_doc_start();
        self.conflict_edit_start = editor.lines.clone();
        self.commit_msg_editor = Some(editor);
        self.editor_save_selected = true;
        self.nav.push(Mode::EditConflict);
    }

    /// The text of the open conflict editor is not the one it began with.
    pub(crate) fn conflict_edit_has_changes(&self) -> bool {
        self.commit_msg_editor.as_ref().is_some_and(|editor| editor.lines != self.conflict_edit_start)
    }

    pub(crate) fn conflict_editor_title(&self) -> String {
        let Some(view) = self.conflict.as_ref() else {
            return String::new();
        };
        format!("Edit conflict {} of {}: {}", view.current + 1, view.answers.len(), view.path)
    }

    /// Keys of the conflict editor. `true`: quit ghh.
    pub(crate) fn handle_conflict_editor(&mut self, key: KeyEvent) -> bool {
        let Some(editor) = self.commit_msg_editor.as_mut() else {
            self.nav.pop();
            return false;
        };
        // Code has tabs; Shift+Tab goes to the buttons.
        if key.code == KeyCode::Tab && editor.insert_mode {
            editor.insert_char('\t');
            return false;
        }
        match handle_editor_key(editor, key) {
            EditorKeyOutcome::Handled => {}
            EditorKeyOutcome::Escape => self.cancel_multiline_editor(),
            EditorKeyOutcome::Submit => return self.activate_multiline_editor_action(),
            EditorKeyOutcome::SwitchButton => self.editor_save_selected = !self.editor_save_selected,
        }
        false
    }

    /// Close the editor without its text; changed text is asked about.
    pub(crate) fn cancel_conflict_editor(&mut self) {
        if !self.conflict_edit_has_changes() {
            return self.close_conflict_editor();
        }
        let lines = vec!["Discard the text typed here?".into(), "The conflict stays as it was.".into()];
        self.ask_conflict(ConflictAsk::DropEdit, lines, false);
    }

    pub(crate) fn close_conflict_editor(&mut self) {
        self.commit_msg_editor = None;
        self.conflict_edit_start.clear();
        self.nav.pop();
    }

    /// Save: the text stands for the conflict. Its line ends are those the
    /// conflict has.
    pub(crate) fn save_conflict_edit(&mut self) {
        let Some(editor) = self.commit_msg_editor.take() else {
            return;
        };
        self.close_conflict_editor();
        let Some(view) = self.conflict.as_ref() else {
            return;
        };
        let at = view.current;
        let Some(conflict) = view.conflict(at) else {
            return;
        };
        let windows = (conflict.raw.split_inclusive(|byte| *byte == b'\n').next()).is_some_and(|line| line.ends_with(b"\r\n"));
        let end = if windows { "\r\n" } else { "\n" };
        // All deleted: neither side stays.
        let empty = editor.lines.iter().all(String::is_empty) && editor.lines.len() == 1;
        // Both sides end without a line end: so does what is typed.
        let no_end = [&conflict.ours, &conflict.theirs].iter().all(|side| !side.is_empty() && !side.ends_with(b"\n"));
        let mut text = editor.lines.join(end);
        if !empty && !no_end {
            text.push_str(end);
        }
        let taken = view.answers[at].taken.clone();
        if self.answer_conflict(at, Answer { taken, edited: Some(text.into_bytes()) }, false) {
            self.say_in_conflict(format!("Conflict {} has your text", at + 1));
            self.show_current_conflict();
        }
    }

    // ── App impl: questions ────────────────

    fn ask_conflict(&mut self, ask: ConflictAsk, lines: Vec<String>, yes: bool) {
        let danger = matches!(ask, ConflictAsk::TakeWhole { .. } | ConflictAsk::StartOver);
        self.nav.push(Mode::Confirm(ConfirmAction::Conflict { ask, lines, danger }, yes));
    }

    /// The files in conflict other than `path`.
    fn other_conflicts(&self, path: &str) -> Vec<String> {
        let mut files = git::conflict_files(&self.repo_path);
        files.retain(|file| file != path);
        files
    }

    /// No conflict is left: is the file done?
    fn ask_resolved(&mut self) {
        let Some(path) = self.conflict.as_ref().map(|view| view.path.clone()) else {
            return;
        };
        let others = self.other_conflicts(&path);
        let next = match others.first() {
            Some(next) => format!("Then {next}: {}.", files_words(others.len())),
            None => "It is the last file in conflict.".into(),
        };
        let lines = vec![format!("Mark {path} resolved?"), "No conflict is left in it (git add).".into(), next];
        self.ask_conflict(ConflictAsk::Resolved, lines, true);
    }

    /// The answers for a file without lines to choose in.
    fn ask_whole_file(&mut self, path: &str, kind: ConflictKind) {
        let sides = git::conflict_sides(&self.repo_path, None);
        let take = |label: String, side: Side| {
            option(label, ChoiceAction::TakeWholeFile { path: path.to_string(), side })
        };
        let (mut lines, mut options) = match kind {
            ConflictKind::Submodule => {
                return self.say_in_staging(format!(
                    "{path} is a submodule: check out the commit you want in it, then Space here marks it resolved."
                ));
            }
            ConflictKind::Deleted(side) => (
                vec![format!("Deleted by {}, changed by {}.", side.word(), side.other().word())],
                vec![take("Keep the changed file".into(), side.other()), take("Delete the file".into(), side)],
            ),
            ConflictKind::OnlyIn(side) => (
                vec![format!("Only {} has a file of this name.", side.word())],
                vec![take("Keep the file".into(), side), take("Delete the file".into(), side.other())],
            ),
            ConflictKind::DeletedByBoth => (
                vec!["Both sides deleted or renamed it.".into()],
                vec![take("Delete the file".into(), Side::Ours)],
            ),
            ConflictKind::Whole | ConflictKind::Lines => (
                vec!["Not a text: only one of the two can stay.".into()],
                vec![
                    take("Take ours".into(), Side::Ours),
                    take("Take theirs".into(), Side::Theirs),
                ],
            ),
        };
        lines.extend([Side::Ours, Side::Theirs].map(|side| truncate(&format!("{:<6}  {}", side.word(), sides.name(side)), 62)));
        options.push(option("Cancel", ChoiceAction::Cancel));
        self.open_choice(RefChoice {
            title: format!("{path}: conflict"),
            lines,
            input: None,
            cursor: 0,
            error: None,
            warn_first: false,
            selected: options.len() - 1,
            options,
        });
    }

    /// An answer of [`Self::ask_conflict`] was Yes.
    pub(crate) fn conflict_confirmed(&mut self, ask: ConflictAsk) {
        match ask {
            ConflictAsk::Resolved => {
                let Some(path) = self.conflict.as_ref().map(|view| view.path.clone()) else {
                    return;
                };
                let result = git::mark_resolved(&self.repo_path, &path);
                self.conflict_file_done(&path, result);
            }
            ConflictAsk::DropEdit => self.close_conflict_editor(),
            ConflictAsk::TakeWhole { path, side } => self.take_whole_file(&path, side),
            ConflictAsk::StartOver => {
                let Some(path) = self.conflict.as_ref().map(|view| view.path.clone()) else {
                    return;
                };
                match git::conflict_again(&self.repo_path, &path) {
                    Ok(()) => {
                        self.read_conflict_again();
                        self.say_in_conflict("The conflicts are as git left them".into());
                    }
                    Err(error) => self.say_in_conflict(format!("Not done: {error}")),
                }
            }
            ConflictAsk::StageWithMarkers { path } => {
                self.say_in_staging(match git::mark_resolved(&self.repo_path, &path) {
                    Ok(()) => format!("{path} is marked resolved, with its marker lines."),
                    Err(error) => format!("{path} was not marked resolved: {error}"),
                });
                self.refresh_staging();
            }
        }
    }

    /// "Mark it resolved?" was answered with No: back to staging, where
    /// `Space` marks it.
    pub(crate) fn leave_conflict_open(&mut self) {
        let Some(path) = self.conflict.as_ref().map(|view| view.path.clone()) else {
            return;
        };
        self.close_conflict();
        self.say_in_staging(format!("{path} is not marked resolved yet: Space does it."));
    }

    /// The whole file from one side; that resolves it.
    pub(crate) fn take_whole_file(&mut self, path: &str, side: Side) {
        let result = git::take_whole_side(&self.repo_path, path, side);
        self.conflict_file_done(path, result);
    }

    /// A file was marked resolved, or could not be: on to the next one in
    /// conflict, and after the last to what the operation waits for.
    fn conflict_file_done(&mut self, path: &str, result: git::Result<()>) {
        if let Err(error) = result {
            let said = format!("{path} was not marked resolved: {error}");
            return match self.conflict {
                Some(_) => self.say_in_conflict(said),
                None => self.say_in_staging(said),
            };
        }
        match self.conflict {
            Some(_) => self.close_conflict(),
            None => self.refresh_staging(),
        }
        self.say_in_staging(format!("{path} is resolved."));
        match self.other_conflicts(path).first() {
            Some(next) => self.open_conflict(next),
            None => self.after_last_conflict(),
        }
    }

    /// No file is in conflict any more: the question that ends the
    /// operation, the one its own key opens.
    fn after_last_conflict(&mut self) {
        // What the operation says when it ends is not to be covered.
        if let Some(staging) = self.staging.as_mut() {
            staging.status_msg = None;
        }
        if self.pull_state.is_some() {
            self.resume_pull();
        } else if self.pick_state.is_some() {
            self.resume_pick();
        } else if git::rebase_in_progress(&self.repo_path) {
            self.open_move_conflict("a conflict, resolved now".into());
        } else {
            let said = match git::operation_in_progress(&self.repo_path) {
                Some(operation) => {
                    format!("All resolved. The {operation} was begun outside ghh: end it there (!: shell)")
                }
                None => "No file is in conflict any more.".into(),
            };
            self.say_in_staging(said);
        }
    }

    /// `Space` on a file in conflict in staging: asks while the file still
    /// has markers. `true`: it was asked, nothing more to do.
    pub(crate) fn space_on_conflict_row(&mut self) -> bool {
        let Some(path) = self.selected_conflict_file() else {
            return false;
        };
        let left = match git::load_conflicts(&self.repo_path, &path) {
            Ok((_, parts)) => parts.iter().filter(|part| matches!(part, Part::Conflict(_))).count(),
            // Markers, but not in pairs: one at least.
            Err(git::Error::ConflictMarkers(_)) => 1,
            // Deleted, or no text: nothing to see here.
            Err(_) => 0,
        };
        if left == 0 {
            return false;
        }
        let what = if left == 1 { "1 conflict".into() } else { format!("{left} conflicts") };
        let lines = vec![
            format!("Mark {path} resolved?"),
            format!("It still has {what}: the marker lines"),
            "would be committed with it. Enter on the file opens it.".into(),
        ];
        self.ask_conflict(ConflictAsk::StageWithMarkers { path }, lines, false);
        true
    }

    /// The file in conflict under the cursor of the files of staging.
    pub(crate) fn selected_conflict_file(&self) -> Option<String> {
        let staging = self.staging.as_ref().filter(|_| matches!(self.mode(), Mode::Staging))?;
        let file = staging.selected_file()?;
        file.in_conflict().then(|| file.path.clone())
    }

    /// "Resolve the conflicts" in the popup of an operation that stopped.
    pub(crate) fn resolve_conflicts(&mut self) {
        let Some(first) = git::conflict_files(&self.repo_path).into_iter().next() else {
            return self.after_last_conflict();
        };
        self.switch_to_bare_view(5);
        if matches!(self.mode(), Mode::Staging) {
            self.open_conflict(&first);
        }
    }

    // ── App impl: the menu and its diffs ────────────────

    pub(crate) fn open_conflict_menu(&mut self, x: u16, y: u16) {
        use ContextMenuAction as Entry;
        let Some(view) = self.conflict.as_ref() else {
            return;
        };
        let take = match view.takes(view.side) {
            true => "Leave this side out  Space",
            false => "Take this side  Space",
        };
        let sides = [Side::Ours, Side::Theirs];
        let mut entries = vec![
            Entry::key(take, KeyCode::Char(' '), "conflict"),
            Entry::key("Edit the result\u{2026}  Enter", KeyCode::Enter, "conflict"),
            Entry::key("Take back the last change  U", KeyCode::Char('U'), "conflict"),
        ];
        let explain: [fn(Side) -> Explain; 3] = [Explain::Changed, Explain::ResultAgainst, Explain::Commits];
        let shown = explain.iter().flat_map(|what| sides.map(|side| ConflictEntry::Explain(what(side))));
        entries.extend(shown.map(Entry::Conflict));
        entries.push(Entry::Conflict(ConflictEntry::Editor));
        entries.extend(sides.map(|side| Entry::Conflict(ConflictEntry::TakeWhole(side))));
        entries.push(Entry::Conflict(ConflictEntry::StartOver));
        self.open_context_menu(x, y, entries);
    }

    pub(crate) fn run_conflict_entry(&mut self, entry: ConflictEntry) {
        let Some((path, sides)) = self.conflict.as_ref().map(|view| (view.path.clone(), view.sides.clone())) else {
            return;
        };
        let lost = "What was chosen and typed for this file is lost.".to_string();
        match entry {
            ConflictEntry::Explain(what) => self.explain_conflict(&path, &sides, what),
            ConflictEntry::Editor => {
                let root = git::worktree_root(&self.repo_path);
                self.ask_for_editor(root.as_deref(), &path);
            }
            ConflictEntry::TakeWhole(side) => {
                let lines = vec![
                    format!("Take the whole file from {}?", side.word()),
                    format!("{path} as {} has it,", sides.name(side)),
                    "and mark it resolved.".into(),
                    lost,
                ];
                self.ask_conflict(ConflictAsk::TakeWhole { path, side }, lines, false);
            }
            ConflictEntry::StartOver => {
                let lines = vec!["Start over with this file?".into(), "Its conflicts as git left them.".into(), lost];
                self.ask_conflict(ConflictAsk::StartOver, lines, false);
            }
        }
    }

    fn explain_conflict(&mut self, path: &str, sides: &Sides, what: Explain) {
        let (Explain::Changed(side) | Explain::ResultAgainst(side) | Explain::Commits(side)) = what;
        let text = match git::explain_conflict(&self.repo_path, path, what) {
            Ok(text) => text,
            Err(error) => return self.say_in_conflict(format!("Cannot be shown: {error}")),
        };
        if text.trim().is_empty() {
            return self.say_in_conflict(match what {
                Explain::Changed(_) => "Both sides made this file new: there is no common version.".into(),
                Explain::ResultAgainst(_) => format!("The result is the same as {}.", side.word()),
                Explain::Commits(_) => format!("No commit of {} is known for this file.", side.word()),
            });
        }
        if let Some(view) = self.conflict.as_mut() {
            view.explained = Some(Explained {
                title: format!("{}: {}", ConflictEntry::Explain(what).label(), sides.name(side)),
                lines: text.lines().map(String::from).collect(),
                scroll: 0,
            });
        }
    }

    // ── App impl: keys and mouse ────────────────

    /// Keys of the conflict editor. `true`: quit ghh.
    pub(crate) fn handle_conflict(&mut self, key: KeyEvent) -> bool {
        let (wide, height) = self.conflict_size();
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        if key.code == KeyCode::Char('q') || (key.code == KeyCode::Char('c') && control) {
            return true;
        }
        if self.conflict.is_none() {
            self.nav.pop();
            return false;
        }
        self.status_message = None;
        let Some(view) = self.conflict.as_mut() else {
            return false;
        };
        let page = height.saturating_sub(1).max(1);
        if let Some(explained) = view.explained.as_mut() {
            // The diff has the whole screen: both halves of it.
            let page = if wide { page * 2 } else { page };
            match key.code {
                KeyCode::Esc | KeyCode::Backspace => view.explained = None,
                KeyCode::Down | KeyCode::Char('j') => explained.scroll += 1,
                KeyCode::Up | KeyCode::Char('k') => explained.scroll = explained.scroll.saturating_sub(1),
                KeyCode::PageDown | KeyCode::Char('p') => explained.scroll += page,
                KeyCode::PageUp | KeyCode::Char('P') => explained.scroll = explained.scroll.saturating_sub(page),
                KeyCode::Home | KeyCode::Char('g') => explained.scroll = 0,
                // Drawing stops it at the end.
                KeyCode::End | KeyCode::Char('G') => explained.scroll = explained.lines.len(),
                _ => {}
            }
            return false;
        }
        let shifted = key.modifiers.contains(KeyModifiers::SHIFT);
        let last = view.answers.len().saturating_sub(1);
        match key.code {
            KeyCode::Left if shifted => view.shift = view.shift.saturating_sub(Self::DIFF_SIDEWAYS_STEP),
            KeyCode::Right if shifted => view.shift += Self::DIFF_SIDEWAYS_STEP,
            KeyCode::Char('(') => view.shift = view.shift.saturating_sub(Self::DIFF_SIDEWAYS_STEP),
            KeyCode::Char(')') => view.shift += Self::DIFF_SIDEWAYS_STEP,
            KeyCode::Left => view.side = Side::Ours,
            KeyCode::Right => view.side = Side::Theirs,
            KeyCode::Tab | KeyCode::BackTab => view.side = view.side.other(),
            KeyCode::Down | KeyCode::Char('j' | 'J') => view.current = (view.current + 1).min(last),
            KeyCode::Up | KeyCode::Char('k' | 'K') => view.current = view.current.saturating_sub(1),
            KeyCode::PageDown | KeyCode::Char('p') => {
                view.scroll = (view.scroll + page).min(view.last_scroll(wide, height));
                return false;
            }
            KeyCode::PageUp | KeyCode::Char('P') => {
                view.scroll = view.scroll.saturating_sub(page);
                return false;
            }
            KeyCode::Home | KeyCode::Char('g') => view.current = 0,
            KeyCode::End | KeyCode::Char('G') => view.current = last,
            KeyCode::Char(' ') => {
                self.toggle_conflict_side();
                return false;
            }
            KeyCode::Enter => {
                self.edit_conflict();
                return false;
            }
            KeyCode::Char('U') => {
                self.undo_conflict_choice();
                return false;
            }
            KeyCode::Char('.') => {
                self.open_conflict_menu(1, 2);
                return false;
            }
            KeyCode::Esc | KeyCode::Backspace => {
                match view.left() {
                    0 => self.ask_resolved(),
                    _ => self.close_conflict(),
                }
                return false;
            }
            _ => return false,
        }
        self.show_current_conflict();
        false
    }

    /// The conflict under a cell, and the side when it is one of the two.
    pub(crate) fn conflict_at(&self, column: u16, row: u16) -> Option<(usize, Option<Side>)> {
        let (first, others) = conflict_regions_in(Self::screen_area()?);
        let view = self.conflict.as_ref().filter(|view| view.explained.is_none())?;
        let mut panes = vec![(first, if others.is_some() { &view.rows.ours } else { &view.rows.one })];
        if let Some((right, lower)) = others {
            panes.extend([(right, &view.rows.theirs), (lower, &view.rows.result)]);
        }
        let (at, (pane, rows)) =
            panes.into_iter().enumerate().find(|(_, (pane, _))| Self::rect_contains(*pane, column, row))?;
        // The borders are no row.
        let line = row.checked_sub(pane.y + 1).filter(|_| row + 1 < pane.bottom())?;
        let row = rows.get(view.scroll + usize::from(line))?;
        let side = match (others.is_some(), at, row.kind) {
            (true, 0, _) => Some(Side::Ours),
            (true, 1, _) => Some(Side::Theirs),
            (false, _, RowKind::Side(side) | RowKind::Head(Some(side))) => Some(side),
            _ => None,
        };
        Some((row.conflict?, side))
    }

    /// The wheel scrolls; a click chooses the conflict and the side under
    /// it (a double click takes it: `mouse_double_click_on_row`).
    pub(crate) fn mouse_in_conflict(&mut self, mouse: MouseEvent) {
        let (wide, height) = self.conflict_size();
        let hit = self.conflict_at(mouse.column, mouse.row);
        let Some(view) = self.conflict.as_mut() else {
            return;
        };
        let last = view.last_scroll(wide, height);
        let scroll = match view.explained.as_mut() {
            Some(explained) => &mut explained.scroll,
            None => &mut view.scroll,
        };
        match mouse.kind {
            MouseEventKind::ScrollUp => *scroll = scroll.saturating_sub(3),
            MouseEventKind::ScrollDown => *scroll += 3,
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some((conflict, side)) = hit {
                    view.current = conflict;
                    view.side = side.unwrap_or(view.side);
                }
                self.status_message = None;
                return;
            }
            _ => return,
        }
        view.scroll = view.scroll.min(last);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::features::commit_list::testing::{draw, set_screen};
    use crate::git::conflict::tests::{diverged, stops};
    use crate::git::refs::testing::run;
    use std::path::PathBuf;

    fn press(app: &mut App, code: KeyCode) {
        app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn keys(app: &mut App, keys: &str) {
        keys.chars().for_each(|key| press(app, KeyCode::Char(key)));
    }

    /// A merge stopped on both conflicts of `code.txt`, staging open on it.
    fn staging(name: &str) -> (App, PathBuf) {
        let dir = diverged(name);
        stops(&dir, &["merge", "feature"]);
        (open_staging(&dir), dir)
    }

    fn open_staging(dir: &Path) -> App {
        set_screen(140, 40);
        let mut app = App::new(dir.to_path_buf(), true);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        app.enter_staging();
        app.finish_staging_reading();
        app
    }

    fn cleanup(dir: &Path) {
        // Not checked, as in the other tests: the thread that loads the
        // history may still have a file open, which Windows does not delete.
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    fn code(dir: &Path) -> String {
        std::fs::read_to_string(dir.join("code.txt")).unwrap()
    }

    fn view(app: &App) -> &ConflictView {
        app.conflict.as_ref().expect("the editor is open")
    }

    fn screen(app: &mut App, width: u16, height: u16) -> Vec<String> {
        let buffer = draw(app, width, height);
        (0..height).map(|y| (0..width).map(|x| buffer[(x, y)].symbol().to_string()).collect()).collect()
    }

    /// Sides are taken in the order of the keys, left out again and taken
    /// back, and the file has it at once; the rest keeps its markers.
    #[test]
    fn each_choice_is_written_and_can_be_taken_back() {
        let (mut app, dir) = staging("conflict-choose");
        let stopped = code(&dir);
        press(&mut app, KeyCode::Enter);
        assert_eq!((view(&app).left(), view(&app).current, view(&app).side), (2, 0, Side::Ours));
        press(&mut app, KeyCode::Right);
        keys(&mut app, " ");
        press(&mut app, KeyCode::Left);
        keys(&mut app, " ");
        assert!(code(&dir).starts_with("1\n2 theirs\n2 ours\n3\n"), "{}", code(&dir));
        assert!(code(&dir).contains("<<<<<<<") && view(&app).left() == 1);
        keys(&mut app, " ");
        assert!(code(&dir).starts_with("1\n2 theirs\n3\n"), "ours is left out again");
        keys(&mut app, "j ");
        assert_eq!(code(&dir), "1\n2 theirs\n3\n4\n5\n6\n7\n8 ours\n9\n");
        assert_eq!(view(&app).left(), 0);
        keys(&mut app, "UUUU");
        assert_eq!(code(&dir), stopped, "as git left it");
        assert!((view(&app).left(), view(&app).current) == (2, 0));
        keys(&mut app, "U");
        assert_eq!(app.status_message.as_deref(), Some("Nothing to take back in this file."));
        // With conflicts left Esc asks nothing.
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Staging) && app.conflict.is_none());
        cleanup(&dir);
    }

    /// The text of one conflict is edited: it starts with what is there,
    /// a tab is a tab, Esc asks about typed text, an empty one drops both
    /// sides, and Space puts a side in place of it.
    #[test]
    fn the_result_is_edited_as_text() {
        let (mut app, dir) = staging("conflict-edit");
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::EditConflict));
        assert_eq!(app.commit_msg_editor.as_ref().unwrap().lines, ["2 ours", "2 theirs"]);
        press(&mut app, KeyCode::Tab);
        keys(&mut app, "x ");
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Confirm(ConfirmAction::Conflict { ask: ConflictAsk::DropEdit, .. }, false)));
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Enter);
        assert!(code(&dir).starts_with("1\n\tx 2 ours\n2 theirs\n3\n"), "{}", code(&dir));
        // Once more, and nothing of it stays.
        press(&mut app, KeyCode::Enter);
        app.commit_msg_editor.as_mut().unwrap().lines = vec![String::new()];
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Enter);
        assert!(code(&dir).starts_with("1\n3\n"), "{}", code(&dir));
        assert_eq!(view(&app).answer_words(), "edited: nothing stays");
        keys(&mut app, " ");
        assert!(code(&dir).starts_with("1\n2 ours\n3\n"));
        keys(&mut app, "UU");
        assert!(code(&dir).starts_with("1\n\tx 2 ours\n"), "the text is back");
        cleanup(&dir);
    }

    /// Windows line ends, and a last line without its end, stay as they
    /// are in a choice and in an edited text.
    #[test]
    fn line_ends_are_kept() {
        let dir = diverged("conflict-line-ends");
        stops(&dir, &["merge", "feature"]);
        std::fs::write(dir.join("code.txt"), "a\r\n<<<<<<< HEAD\r\no\r\n=======\r\nt\r\n>>>>>>> feature\r\nend").unwrap();
        let mut app = open_staging(&dir);
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Enter);
        keys(&mut app, "x");
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Enter);
        assert_eq!(code(&dir), "a\r\nxo\r\nt\r\nend");
        press(&mut app, KeyCode::Right);
        keys(&mut app, " ");
        assert_eq!(code(&dir), "a\r\nt\r\nend");
        cleanup(&dir);
    }

    /// `core.autocrlf` on, as Git for Windows has it: git writes the file
    /// with CRLF, a side taken and a typed text keep them, and the index
    /// gets LF.
    #[test]
    fn with_autocrlf_the_result_keeps_crlf() {
        let dir = diverged("conflict-autocrlf");
        run(&dir, &["config", "core.autocrlf", "true"]);
        stops(&dir, &["merge", "feature"]);
        assert!(code(&dir).starts_with("1\r\n<<<<<<< HEAD\r\n2 ours\r\n"), "{:?}", code(&dir));
        let mut app = open_staging(&dir);
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Right);
        keys(&mut app, " j");
        press(&mut app, KeyCode::Enter);
        keys(&mut app, "x");
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Enter);
        assert_eq!(code(&dir), "1\r\n2 theirs\r\n3\r\n4\r\n5\r\n6\r\n7\r\nx8 ours\r\n8 theirs\r\n9\r\n");
        run(&dir, &["add", "code.txt"]);
        let staged = std::process::Command::new("git").arg("-C").arg(&dir).args(["show", ":code.txt"]).output().unwrap().stdout;
        assert_eq!(String::from_utf8_lossy(&staged), "1\n2 theirs\n3\n4\n5\n6\n7\nx8 ours\n8 theirs\n9\n");
        cleanup(&dir);
    }

    /// A file saved by something else meanwhile is read again: by the
    /// main loop, and by a choice that comes before it looked.
    #[test]
    fn a_file_changed_outside_is_not_written_over() {
        let (mut app, dir) = staging("conflict-outside");
        press(&mut app, KeyCode::Enter);
        let outside = code(&dir).replace("1\n", "one, outside\n");
        std::fs::write(dir.join("code.txt"), &outside).unwrap();
        keys(&mut app, " ");
        assert_eq!(code(&dir), outside);
        assert!(app.status_message.as_deref().unwrap().contains("changed outside ghh"), "{:?}", app.status_message);
        keys(&mut app, " ");
        assert!(code(&dir).starts_with("one, outside\n2 ours\n3\n"), "{}", code(&dir));
        std::fs::write(dir.join("code.txt"), "all done elsewhere\n").unwrap();
        app.look_at_conflict_file();
        assert!(view(&app).answers.is_empty());
        // Markers that do not pair: nothing to show, the file stays.
        std::fs::write(dir.join("code.txt"), "<<<<<<< a\nx\n").unwrap();
        app.look_at_conflict_file();
        assert!(app.conflict.is_none() && matches!(app.mode(), Mode::Staging));
        press(&mut app, KeyCode::Enter);
        assert!(app.conflict.is_none());
        assert!(app.staging.as_ref().unwrap().status_msg.as_deref().unwrap().contains("do not pair"));
        assert_eq!(code(&dir), "<<<<<<< a\nx\n");
        cleanup(&dir);
    }

    /// The last conflict: Esc asks to mark the file, No only leaves, Yes
    /// marks it. A merge begun in a shell is ended there, and that is said.
    #[test]
    fn esc_after_the_last_conflict_marks_the_file() {
        let (mut app, dir) = staging("conflict-resolved");
        press(&mut app, KeyCode::Enter);
        keys(&mut app, " j ");
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Confirm(ConfirmAction::Conflict { ask: ConflictAsk::Resolved, .. }, true)));
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Staging));
        assert_eq!(git::conflict_files(&dir), ["code.txt"]);
        // Again: nothing left to choose, so it asks at once.
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::Staging) && app.conflict.is_none());
        assert!(git::conflict_files(&dir).is_empty());
        let said = app.staging.as_ref().unwrap().status_msg.clone().unwrap();
        assert!(said.starts_with("All resolved. The merge was begun outside ghh"), "{said}");
        cleanup(&dir);
    }

    /// Space in staging asks, with No selected, while markers are left.
    #[test]
    fn staging_asks_before_markers_are_marked_resolved() {
        let (mut app, dir) = staging("conflict-space");
        keys(&mut app, " ");
        let Mode::Confirm(action @ ConfirmAction::Conflict { .. }, false) = app.mode() else {
            panic!("{:?}", app.mode());
        };
        assert!(action.prompt_lines().join(" ").contains("still has 2 conflicts"));
        press(&mut app, KeyCode::Enter);
        assert_eq!(git::conflict_files(&dir), ["code.txt"]);
        keys(&mut app, " y");
        assert!(git::conflict_files(&dir).is_empty());
        cleanup(&dir);
    }

    /// The menu: a whole side and starting over ask as DANGER with No
    /// selected; what explains the conflict is a diff that Esc closes.
    #[test]
    fn entries_of_the_menu() {
        let (mut app, dir) = staging("conflict-menu");
        let stopped = code(&dir);
        press(&mut app, KeyCode::Enter);
        keys(&mut app, " ");
        app.run_conflict_entry(ConflictEntry::StartOver);
        assert!(matches!(app.mode(), Mode::Confirm(action, false) if action.is_dangerous()));
        keys(&mut app, "y");
        // git names the sides by these words now.
        assert_eq!(code(&dir), stopped.replace("HEAD", "ours").replace(">>>>>>> feature", ">>>>>>> theirs"));
        for (entry, text) in [
            (Explain::Changed(Side::Theirs), "+2 theirs"),
            (Explain::ResultAgainst(Side::Ours), "<<<<<<<"),
            (Explain::Commits(Side::Ours), "main change"),
        ] {
            app.run_conflict_entry(ConflictEntry::Explain(entry));
            let lines = screen(&mut app, 80, 24);
            assert!(lines.iter().any(|line| line.contains(text)), "{entry:?}: {lines:#?}");
            press(&mut app, KeyCode::Esc);
            assert!(view(&app).explained.is_none());
        }
        app.run_conflict_entry(ConflictEntry::TakeWhole(Side::Theirs));
        assert!(matches!(app.mode(), Mode::Confirm(action, false) if action.is_dangerous()));
        keys(&mut app, "y");
        assert!(code(&dir).contains("2 theirs") && code(&dir).contains("8 theirs"));
        assert!(git::conflict_files(&dir).is_empty() && app.conflict.is_none());
        cleanup(&dir);
    }

    /// One side deleted the file: the answers are asked, and waiting is
    /// the one selected.
    #[test]
    fn a_file_without_two_texts_is_a_question() {
        let dir = diverged("conflict-deleted");
        run(&dir, &["checkout", "-q", "feature"]);
        run(&dir, &["rm", "-q", "code.txt"]);
        run(&dir, &["commit", "-qm", "no code"]);
        run(&dir, &["checkout", "-q", "main"]);
        stops(&dir, &["merge", "feature"]);
        let mut app = open_staging(&dir);
        press(&mut app, KeyCode::Enter);
        let choice = app.ref_choice.as_ref().expect("a question");
        let labels: Vec<&str> = choice.options.iter().map(|option| option.label.as_str()).collect();
        assert_eq!((labels, choice.selected), (vec!["Keep the changed file", "Delete the file", "Cancel"], 2));
        app.ref_choice.as_mut().unwrap().selected = 1;
        press(&mut app, KeyCode::Enter);
        assert!(!dir.join("code.txt").exists() && git::conflict_files(&dir).is_empty());
        cleanup(&dir);
    }

    /// A pick of ghh that stopped: its popup opens the file, and after the
    /// last conflict it is there again, on Continue.
    #[test]
    fn the_popup_of_an_operation_leads_in_and_comes_back() {
        let dir = diverged("conflict-pick");
        stops(&dir, &["cherry-pick", "feature"]);
        let mut app = open_staging(&dir);
        app.pick_state = serde_json::from_value(serde_json::json!({
            "operation": "Pick", "branch": "main", "hash": git::ref_hash(&dir, "feature").unwrap(),
            "before": git::ref_hash(&dir, "main").unwrap(), "stash": null,
        }))
        .unwrap();
        app.resume_pick();
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::Conflict), "{:?}", app.mode());
        keys(&mut app, " j ");
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Enter);
        let choice = app.ref_choice.as_ref().expect("the popup of the pick");
        assert!(choice.options[choice.selected].label.starts_with("Continue"), "{choice:?}");
        cleanup(&dir);
    }

    /// From 120 columns three panes whose rows stand side by side, below
    /// it one; the keys row fits 80 columns and the view follows a resize.
    #[test]
    fn one_pane_or_three() {
        let (mut app, dir) = staging("conflict-panes");
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Right);
        keys(&mut app, " ");
        let rows = &view(&app).rows;
        assert!(rows.ours.len() == rows.theirs.len() && rows.ours.len() == rows.result.len());
        let wide = screen(&mut app, 120, 30);
        assert!(wide[1].contains("ours: main") && wide[1].contains("theirs: feature [taken]"), "{wide:#?}");
        let both = wide.iter().find(|line| line.contains("2 ours")).unwrap();
        assert!(both.contains("+2 theirs"), "{both}");
        assert!(wide.iter().any(|line| line.contains("result: code.txt  conflict 1: from theirs")));
        assert!(wide[0].contains("h: help"));
        let narrow = screen(&mut app, 80, 24);
        assert!(narrow[0].trim_end().ends_with("Esc: back"), "{}", narrow[0]);
        for text in ["ours    main", "theirs  feature  [taken]", "result  from theirs", "? conflict 2"] {
            assert_eq!(narrow.iter().any(|line| line.contains(text)), !text.starts_with('?'), "{text} {narrow:#?}");
        }
        // Too low for all of it: the conflict gone to is on screen.
        keys(&mut app, "j");
        for (width, height) in [(80, 10), (130, 12), (80, 8)] {
            let lines = screen(&mut app, width, height);
            assert!(lines.iter().any(|line| line.contains("8 theirs")), "{width}x{height} {lines:#?}");
        }
        screen(&mut app, 20, 3);
        cleanup(&dir);
    }

    /// A click chooses, a double click takes the side, on the result it
    /// opens the text.
    #[test]
    fn the_mouse_chooses_and_takes() {
        let (mut app, dir) = staging("conflict-mouse");
        press(&mut app, KeyCode::Enter);
        let lines = screen(&mut app, 140, 40);
        let at = |text: &str| {
            let row = lines.iter().position(|line| line.contains(text)).unwrap();
            let column = lines[row].split(text).next().unwrap().chars().count();
            (column as u16, row as u16)
        };
        let click = |app: &mut App, (column, row): (u16, u16)| {
            app.handle_mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column,
                row,
                modifiers: KeyModifiers::NONE,
            });
        };
        click(&mut app, at("8 theirs"));
        assert_eq!((view(&app).current, view(&app).side, view(&app).left()), (1, Side::Theirs, 2));
        click(&mut app, at("8 theirs"));
        assert!(code(&dir).contains("7\n8 theirs\n9\n"), "{}", code(&dir));
        let result = at("conflict 1: nothing");
        let result = (result.0, lines.iter().rposition(|line| line.contains("conflict 1: nothing taken yet (")).unwrap() as u16);
        click(&mut app, result);
        assert_eq!(view(&app).current, 0);
        click(&mut app, result);
        assert!(matches!(app.mode(), Mode::EditConflict));
        cleanup(&dir);
    }
}

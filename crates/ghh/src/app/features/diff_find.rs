//! Search inside the diff on screen (ticket G-0038): a find bar on the
//! lower border of the diff pane, every occurrence marked, `n` / `N` from
//! one to the next. One search for the app, as there is one diff pane on
//! screen at a time; it is counted again whenever that pane shows
//! another text.
//!
//! The state is part of `DiffLook`, which every diff pane is drawn with;
//! here are the matching, the five views behind "the diff on screen",
//! and the keys.

use crate::app::App;
use crate::app::editor::history::{InputKind, Walk};
use crate::app::editor::line::{LineEdit, edit_line, insert_text};
use crate::app::features::diff_files::SideFocus;
use crate::app::features::refs::RefsFocus;
use crate::app::features::staging::StagingFocus;
use crate::app::models::{CommitListFocus, Mode};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// One occurrence: the line of the text shown, and from which character
/// to which (the end not included) of that line as it is drawn
/// (`sanitize_diff_line`: a tab is four blanks).
pub type Match = (u32, u32, u32);

/// No more matches than this are kept: a letter typed into the bar on a
/// diff of a million lines must not take the memory. The counter then
/// says "+".
// ponytail: a fixed cap; the matches past it are not reachable with n.
// Count lazily around the pane if a diff that large is ever searched.
pub const MOST_MATCHES: usize = 200_000;

/// Lines left above a match the pane was scrolled to.
const ROWS_ABOVE: usize = 3;

/// Lines kept above and below a matching line when the diff is folded
/// to its matches (`z`).
const AROUND: usize = 2;

/// The first character of a row that stands for lines left out of a
/// folded diff (`⋯ 164 lines`). No line of a diff starts with it.
pub const GAP: char = '\u{22ef}';

/// The diff folded to the lines that have a match (`z` in the diff
/// pane): what the pane shows in place of the whole text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Fold {
    /// The matching lines with `AROUND` lines around each, the
    /// `diff --git` line of their file before them, and a `GAP` row
    /// wherever lines are left out.
    pub lines: Vec<String>,
    /// For each of `lines`, which line of the whole text it is (a `GAP`
    /// row: the line after the gap): where the pane is when unfolded.
    pub origin: Vec<u32>,
    /// The old and the new line number of each of `lines`, as the whole
    /// text has them: a folded text has lost the hunk headers they are
    /// counted from.
    pub numbers: Vec<(Option<usize>, Option<usize>)>,
    /// The whole text this was folded from: where it is kept, how long.
    source: (usize, usize),
}

impl Fold {
    /// `lines` is the text this was folded from.
    pub fn is_of(&self, lines: &[String]) -> bool {
        self.source == (lines.as_ptr() as usize, lines.len())
    }
}

/// Fold `lines` to its `matches` (in the order of the text): the folded
/// text, and the matches as lines of it.
pub fn fold_lines(lines: &[String], matches: &[Match]) -> (Fold, Vec<Match>) {
    let mut fold = Fold { source: (lines.as_ptr() as usize, lines.len()), ..Default::default() };
    // Which folded row each kept line became, in the order of the text.
    let mut rows: Vec<(u32, u32)> = Vec::new();
    // The line after the last one kept, the next line to look at for a
    // file header, and the last file header seen.
    let (mut after, mut scan, mut header) = (0usize, 0usize, None::<usize>);
    let gap = |fold: &mut Fold, from: usize, to: usize| {
        if to > from {
            let count = to - from;
            fold.lines.push(format!("{GAP} {count} line{}", if count == 1 { "" } else { "s" }));
            fold.origin.push(to.min(lines.len().saturating_sub(1)) as u32);
            fold.numbers.push((None, None));
        }
    };
    let mut at = 0;
    while at < matches.len() {
        // One run of lines: this match and every next one whose lines
        // around touch it.
        let start = (matches[at].0 as usize).saturating_sub(AROUND).max(after);
        let mut end = (matches[at].0 as usize + AROUND + 1).min(lines.len());
        while at < matches.len() && (matches[at].0 as usize).saturating_sub(AROUND) <= end {
            end = end.max((matches[at].0 as usize + AROUND + 1).min(lines.len()));
            at += 1;
        }
        // The file the run is in, when its header is not kept anyway.
        while scan < start {
            if lines[scan].starts_with("diff --git ") {
                header = Some(scan);
            }
            scan += 1;
        }
        if let Some(header) = header.take().filter(|header| *header >= after) {
            gap(&mut fold, after, header);
            fold.lines.push(lines[header].clone());
            fold.origin.push(header as u32);
            fold.numbers.push((None, None));
            after = header + 1;
        }
        gap(&mut fold, after, start);
        let numbers = crate::ui::screens::diff::line_numbers(lines, start, end);
        for (line, number) in (start..end).zip(numbers) {
            rows.push((line as u32, fold.lines.len() as u32));
            fold.lines.push(lines[line].clone());
            fold.origin.push(line as u32);
            fold.numbers.push(number);
        }
        after = end;
        scan = scan.max(end);
    }
    gap(&mut fold, after, lines.len());
    let folded = (matches.iter())
        .filter_map(|&(line, from, to)| {
            let row = rows.binary_search_by_key(&line, |kept| kept.0).ok()?;
            Some((rows[row].1, from, to))
        })
        .collect();
    (fold, folded)
}

/// The find bar while it is typed into.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FindInput {
    pub cursor: usize,
    /// The search and the place of the pane before the bar was opened:
    /// `Esc` puts both back.
    pub kept_text: String,
    pub kept_scroll: usize,
    /// `↑` / `↓` through earlier searches.
    pub walk: Option<Walk>,
}

/// The search of the diff on screen.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DiffFind {
    /// What is searched for; empty: no search. While the bar is open,
    /// what is typed so far.
    pub text: String,
    /// The bar is open.
    pub input: Option<FindInput>,
    /// Every occurrence in the text shown, in its order.
    pub matches: Vec<Match>,
    /// The match `n` / `N` last went to; `None` after a new text or a
    /// new diff.
    pub current: Option<usize>,
    /// There are more matches than `MOST_MATCHES`.
    pub more: bool,
    /// Said beside the search until the next hop ("from the top").
    pub note: Option<&'static str>,
    /// `z`: the pane shows only the lines with a match. `matches` are
    /// then lines of `Fold::lines`.
    pub fold: Option<Fold>,
    /// Which lines (where they are kept, how many) and which text
    /// `matches` was counted for.
    counted: (usize, usize, String),
}

impl DiffFind {
    /// A search is kept or being typed.
    pub fn active(&self) -> bool {
        !self.text.is_empty() || self.input.is_some()
    }

    /// The fold, when it is on and `lines` is the text it was made from.
    pub fn folded(&self, lines: &[String]) -> Option<&Fold> {
        self.fold.as_ref().filter(|fold| fold.is_of(lines))
    }

    /// Which line of the whole text the pane is at when it shows line
    /// `scroll` (the same line unless the diff is folded).
    pub fn origin_line(&self, scroll: usize) -> usize {
        match &self.fold {
            Some(fold) => (fold.origin.get(scroll).or(fold.origin.last())).map_or(0, |line| *line as usize),
            None => scroll,
        }
    }

    /// The matches of one line of the text shown.
    pub fn on_line(&self, line: usize) -> &[Match] {
        let line = line as u32;
        let from = self.matches.partition_point(|found| found.0 < line);
        let to = self.matches.partition_point(|found| found.0 <= line);
        &self.matches[from..to]
    }

    /// How many matches each file of the patch has, for the Files
    /// column. `only`: the one file the pane is narrowed to — the text
    /// searched is its part alone, the other files are not known.
    /// Empty without a search.
    pub fn per_file(&self, files: &[crate::app::models::CommitDiffFile], only: Option<usize>) -> Vec<usize> {
        if self.text.is_empty() || self.matches.is_empty() {
            return Vec::new();
        }
        // Folded: the matches are lines of the fold, the files start at
        // lines of the whole text.
        let before = |line: usize| self.matches.partition_point(|found| self.origin_line(found.0 as usize) < line);
        (0..files.len())
            .map(|index| match only {
                Some(picked) if picked == index => self.matches.len(),
                Some(_) => 0,
                None => {
                    let end = files.get(index + 1).map_or(usize::MAX, |next| next.diff_line);
                    before(end) - before(files[index].diff_line)
                }
            })
            .collect()
    }

    /// For the title of the pane: `match 3 / 17`, `17 matches` before
    /// the first hop, `no match`. `None` without a search.
    pub fn counter(&self) -> Option<String> {
        if self.text.is_empty() {
            return None;
        }
        let more = if self.more { "+" } else { "" };
        Some(match (self.matches.len(), self.current) {
            (0, _) => "no match".to_string(),
            (count, Some(at)) => format!("match {} / {count}{more}", at + 1),
            (1, None) => "1 match".to_string(),
            (count, None) => format!("{count}{more} matches"),
        })
    }
}

/// Every occurrence of `text` in `lines`, and whether the search stopped
/// at `MOST_MATCHES`. Plain text; small letters only find either case, a
/// capital letter in `text` makes case count. Picture rows are not text.
pub fn find_matches(lines: &[String], text: &str) -> (Vec<Match>, bool) {
    let exact = text.chars().any(char::is_uppercase);
    let fold = |c: char| if exact { c } else { c.to_lowercase().next().unwrap_or(c) };
    let needle: Vec<char> = text.chars().map(fold).collect();
    let mut found = Vec::new();
    if needle.is_empty() {
        return (found, false);
    }
    // Nearly every line of a diff is plain ASCII without a tab: it is
    // drawn as it is, a byte a column, and searched without a copy.
    let ascii_needle: Option<Vec<u8>> = text.is_ascii().then(|| needle.iter().map(|c| *c as u8).collect());
    for (index, line) in lines.iter().enumerate() {
        if line.starts_with(crate::git::binary::PICTURE_ROW) {
            continue;
        }
        let mut push = |from: usize, to: usize| {
            found.push((index as u32, from as u32, to as u32));
            found.len() >= MOST_MATCHES
        };
        let bytes = line.as_bytes();
        if let Some(needle) = ascii_needle.as_deref().filter(|_| line.is_ascii() && !bytes.iter().any(u8::is_ascii_control)) {
            let same = |at: usize| match exact {
                true => bytes[at..at + needle.len()] == *needle,
                false => bytes[at..at + needle.len()].iter().zip(needle).all(|(a, b)| a.to_ascii_lowercase() == *b),
            };
            let mut at = 0;
            while at + needle.len() <= bytes.len() {
                if !same(at) {
                    at += 1;
                } else if push(at, at + needle.len()) {
                    return (found, true);
                } else {
                    // Occurrences do not overlap: `aa` is in `aaaa` twice.
                    at += needle.len();
                }
            }
            continue;
        }
        // As drawn: the columns of a match are those of the pane.
        let shown: Vec<char> = crate::ui::screens::diff::sanitize_diff_line(line).chars().map(fold).collect();
        let mut at = 0;
        while at + needle.len() <= shown.len() {
            if shown[at..at + needle.len()] != needle[..] {
                at += 1;
            } else if push(at, at + needle.len()) {
                return (found, true);
            } else {
                at += needle.len();
            }
        }
    }
    (found, false)
}

impl App {
    // ── App impl: the diff on screen, whichever view shows it ───────────

    /// A view whose diff can be searched is on screen, with its diff.
    fn find_view(&self) -> bool {
        matches!(self.mode(), Mode::Normal | Mode::Staging | Mode::Stash | Mode::UndoList | Mode::Refs | Mode::Repos | Mode::Reflog | Mode::Compare)
            && self.diff_on_screen()
    }

    /// The lines the diff pane on screen shows (the part of the one file
    /// picked, when one is). `None`: no diff, or it is still read.
    /// The whole diff of what the view on screen has selected (commit,
    /// stash, entry; in staging the file), not narrowed to the file
    /// picked in a Files column: what "Copy all diff changes" copies. `None` while it
    /// is read, and when there is none.
    pub(crate) fn diff_whole_lines(&self) -> Option<&[String]> {
        let lines: &[String] = match self.mode() {
            Mode::Normal => self.commit_diff_cache.get(self.selected_diff_key()?)?,
            Mode::Staging => &self.staging.as_ref()?.diff_lines,
            Mode::Stash => &self.stash.as_ref()?.diff_lines,
            Mode::Reflog => &self.reflog.as_ref()?.diff_lines,
            Mode::Refs | Mode::Repos | Mode::Compare => &self.side_refs().filter(|refs| refs.changes_shown())?.side.changes,
            Mode::UndoList => &self.undo_view.as_ref().filter(|view| view.changes_shown())?.changes,
            _ => return None,
        };
        (!lines.is_empty()).then_some(lines)
    }

    pub(crate) fn diff_on_screen_lines(&self) -> Option<&[String]> {
        if !self.find_view() {
            return None;
        }
        match self.mode() {
            Mode::Normal => self.shown_diff_lines(),
            Mode::Staging => self.staging.as_ref().map(|staging| staging.diff_lines.as_slice()),
            Mode::Stash => self.stash.as_ref().map(|stash| stash.files.shown(&stash.diff_lines)),
            Mode::Reflog => self.reflog.as_ref().map(|view| view.shown_lines()),
            Mode::Refs | Mode::Repos | Mode::Compare => (self.side_refs())
                .filter(|refs| refs.changes_shown())
                .map(|refs| refs.side.files.shown(&refs.side.changes)),
            Mode::UndoList => (self.undo_view.as_ref())
                .filter(|view| view.changes_shown())
                .map(|view| view.files.shown(&view.changes)),
            _ => None,
        }
    }

    /// The first line the diff pane on screen shows.
    pub(crate) fn diff_on_screen_scroll(&mut self) -> Option<&mut usize> {
        match self.mode() {
            Mode::Normal => Some(&mut self.commit_diff_scroll),
            Mode::Staging => self.staging.as_mut().map(|staging| &mut staging.diff_scroll),
            Mode::Stash => self.stash.as_mut().map(|stash| &mut stash.diff_scroll),
            Mode::Reflog => self.reflog.as_mut().map(|view| &mut view.diff_scroll),
            Mode::Refs | Mode::Repos | Mode::Compare => self.side_refs_mut().map(|refs| &mut refs.side.changes_scroll),
            Mode::UndoList => self.undo_view.as_mut().map(|view| &mut view.changes_scroll),
            _ => None,
        }
    }

    /// The keys of the view go to its diff pane.
    pub(crate) fn diff_pane_focused(&self) -> bool {
        if !self.find_view() {
            return false;
        }
        match self.mode() {
            Mode::Normal => self.commit_list_focus == CommitListFocus::Diff,
            Mode::Staging => self.staging.as_ref().is_some_and(|staging| staging.focus == StagingFocus::Diff),
            Mode::Stash => self.stash.as_ref().is_some_and(|stash| stash.focus == SideFocus::Changes),
            Mode::Reflog => self.reflog.as_ref().is_some_and(|view| view.focus == SideFocus::Changes),
            Mode::Refs | Mode::Repos | Mode::Compare => self.side_refs().is_some_and(|refs| refs.side.focus == RefsFocus::Changes),
            Mode::UndoList => self.undo_view.as_ref().is_some_and(|view| view.focus == SideFocus::Changes),
            _ => false,
        }
    }

    /// Where the diff pane of the view on screen is.
    pub(crate) fn diff_pane_rect(&self) -> Option<ratatui::layout::Rect> {
        if !self.find_view() {
            return None;
        }
        match self.mode() {
            Mode::Staging => self.staging_regions().map(|(_, diff, _)| diff),
            _ => self.files_patch_regions().map(|(_, patch)| patch),
        }
    }

    /// Give the keys of the view to its diff pane.
    pub(crate) fn focus_diff_pane(&mut self) {
        match self.mode() {
            Mode::Normal => self.commit_list_focus = CommitListFocus::Diff,
            Mode::Staging => {
                if let Some(staging) = self.staging.as_mut() {
                    staging.focus = StagingFocus::Diff;
                }
            }
            Mode::Stash => {
                if let Some(stash) = self.stash.as_mut() {
                    stash.focus = SideFocus::Changes;
                }
            }
            Mode::Reflog => {
                if let Some(view) = self.reflog.as_mut() {
                    view.focus = SideFocus::Changes;
                }
            }
            Mode::Refs | Mode::Repos | Mode::Compare => {
                if let Some(refs) = self.side_refs_mut() {
                    refs.side.focus = RefsFocus::Changes;
                }
            }
            Mode::UndoList => {
                if let Some(view) = self.undo_view.as_mut() {
                    view.focus = SideFocus::Changes;
                }
            }
            _ => {}
        }
    }

    // ── App impl: counting and going to a match ─────────────────────────

    /// Before a diff pane is drawn, and before a hop: the matches are
    /// those of the text on screen. Another commit, stash or file is
    /// counted again; the pane is not moved by that.
    pub(crate) fn refresh_diff_find(&mut self) {
        if self.diff_look.find.text.is_empty() {
            if !self.diff_look.find.matches.is_empty() {
                let input = self.diff_look.find.input.take();
                self.diff_look.find = DiffFind { input, ..Default::default() };
            }
            return;
        }
        let text = self.diff_look.find.text.clone();
        let lines = self.diff_on_screen_lines().unwrap_or(&[]);
        let counted = (lines.as_ptr() as usize, lines.len(), text);
        if self.diff_look.find.counted == counted {
            // Folded: the pane ends where the folded text ends, whatever
            // the view allows for the whole one.
            if let Some(last) = self.diff_look.find.fold.as_ref().map(|fold| fold.lines.len().saturating_sub(1))
                && let Some(scroll) = self.diff_on_screen_scroll()
            {
                *scroll = (*scroll).min(last);
            }
            return;
        }
        let (matches, more) = find_matches(lines, &counted.2);
        let find = &mut self.diff_look.find;
        (find.matches, find.more, find.counted) = (matches, more, counted);
        find.current = None;
        find.note = None;
        // Folded stays folded: the new text from its top.
        if find.fold.take().is_some() {
            if let Some(scroll) = self.diff_on_screen_scroll() {
                *scroll = 0;
            }
            self.fold_diff();
        }
    }

    /// The commit list was searched for a text in the code: the diffs
    /// are searched for it too, so that a commit found shows why. It goes
    /// with that search, unless another text was typed meanwhile.
    pub(crate) fn follow_code_search(&mut self) {
        let code = (self.search.executed_terms.as_ref())
            .filter(|_| !self.search.matches.is_empty())
            .and_then(|terms| terms.code.as_ref());
        if self.diff_look.code_find.as_ref() == code || self.diff_look.find.input.is_some() {
            return;
        }
        let code = code.cloned();
        let before = std::mem::replace(&mut self.diff_look.code_find, code.clone());
        match code {
            Some(text) => self.diff_look.find.text = text,
            None if before.as_ref() == Some(&self.diff_look.find.text) => self.drop_diff_find(),
            None => {}
        }
    }

    /// Fold the diff on screen to its matches (which are lines of the
    /// whole text now); the pane stays at the line it was at, or at the
    /// next one kept.
    fn fold_diff(&mut self) {
        let lines = self.diff_on_screen_lines().unwrap_or(&[]);
        let (fold, matches) = fold_lines(lines, &self.diff_look.find.matches);
        let top = self.diff_on_screen_scroll().map_or(0, |scroll| *scroll);
        let row = fold.origin.partition_point(|line| (*line as usize) < top).min(fold.lines.len().saturating_sub(1));
        if let Some(scroll) = self.diff_on_screen_scroll() {
            *scroll = row;
        }
        let find = &mut self.diff_look.find;
        find.matches = matches;
        find.fold = Some(fold);
        self.clear_text_selection();
    }

    /// The whole text again, at the line the folded pane was at; the
    /// current match stays the current one.
    pub(crate) fn unfold_diff(&mut self) {
        let Some(scroll) = self.diff_on_screen_scroll().map(|scroll| *scroll) else {
            return;
        };
        let find = &mut self.diff_look.find;
        if find.fold.is_none() {
            return;
        }
        let line = find.origin_line(scroll);
        let (current, note) = (find.current, find.note);
        find.fold = None;
        find.counted = Default::default();
        if let Some(scroll) = self.diff_on_screen_scroll() {
            *scroll = line;
        }
        self.refresh_diff_find();
        (self.diff_look.find.current, self.diff_look.find.note) = (current, note);
        self.clear_text_selection();
    }

    /// `z` in the diff pane, with a search: only the lines with a match
    /// (and the lines around them), or all lines again. As `z` in the
    /// commit list shows only the commits found.
    pub(crate) fn toggle_diff_fold(&mut self) {
        self.refresh_diff_find();
        if self.diff_look.find.fold.is_some() {
            self.unfold_diff();
        } else if !self.diff_look.find.matches.is_empty() {
            self.fold_diff();
        }
    }

    /// Scroll the pane so that the match is in it, down and sideways,
    /// and make it the current one.
    fn show_diff_match(&mut self, index: usize) {
        let Some(&(line, from, to)) = self.diff_look.find.matches.get(index) else {
            return;
        };
        let (line, from, to) = (line as usize, from as usize, to as usize);
        self.diff_look.find.current = Some(index);
        // What the last frame showed: lines from the scroll on, columns
        // from the shift on.
        let (columns, drawn) = (self.diff_look.columns, self.diff_look.lines_drawn);
        let mut moved = false;
        if let Some(scroll) = self.diff_on_screen_scroll()
            && !(*scroll..*scroll + drawn).contains(&line)
        {
            *scroll = line.saturating_sub(ROWS_ABOVE);
            moved = true;
        }
        // Lines cut at the right border: the match may be past it.
        let look = &mut self.diff_look;
        if !look.wrap && columns > 0 && (from < look.shift || to > look.shift.saturating_add(columns)) {
            look.shift = if to <= columns { 0 } else { from.saturating_sub(columns / 3) };
            moved = true;
        }
        // A selection is cells of the screen: the text under it moved.
        if moved {
            self.clear_text_selection();
        }
    }

    /// `n` / `N`, `]` / `[`: to the next or the previous match, around
    /// the ends. The first hop goes from where the pane is.
    pub(crate) fn hop_diff_match(&mut self, forward: bool) {
        self.refresh_diff_find();
        let count = self.diff_look.find.matches.len();
        if count == 0 {
            return;
        }
        let top = self.diff_on_screen_scroll().map_or(0, |scroll| *scroll) as u32;
        let find = &mut self.diff_look.find;
        let (to, around) = match (find.current, forward) {
            (Some(at), true) => ((at + 1) % count, at + 1 == count),
            (Some(at), false) => (at.checked_sub(1).unwrap_or(count - 1), at == 0),
            // From the top line of the pane on, or the last one above it.
            (None, true) => {
                let at = find.matches.partition_point(|found| found.0 < top);
                (at % count, at == count)
            }
            (None, false) => {
                let at = find.matches.partition_point(|found| found.0 < top);
                (at.checked_sub(1).unwrap_or(count - 1), at == 0)
            }
        };
        find.note = match (around, forward) {
            (false, _) => None,
            (true, true) => Some("went on from the top"),
            (true, false) => Some("went on from the end"),
        };
        self.show_diff_match(to);
    }

    /// `Z` in the diff pane: no search any more.
    pub(crate) fn drop_diff_find(&mut self) {
        self.unfold_diff();
        self.diff_look.find = DiffFind::default();
    }

    // ── App impl: the find bar ───────────────────────────────────────────

    /// The find bar is open and on screen: every key is text there.
    pub(crate) fn diff_find_typing(&self) -> bool {
        self.diff_look.find.input.is_some() && self.find_view()
    }

    /// `/` in the diff pane, `Ctrl+F`, "Find in diff" of the menu: open
    /// the bar, empty; the keys of the view go to the diff pane.
    pub(crate) fn open_diff_find(&mut self) {
        if !self.find_view() {
            return;
        }
        self.focus_diff_pane();
        // Typed into the whole text: a folded one changes with each letter.
        self.unfold_diff();
        let kept_scroll = self.diff_on_screen_scroll().map_or(0, |scroll| *scroll);
        let find = &mut self.diff_look.find;
        find.input = Some(FindInput {
            cursor: 0,
            kept_text: std::mem::take(&mut find.text),
            kept_scroll,
            walk: None,
        });
        self.refresh_diff_find();
    }

    /// The text of the bar changed: count, and show the first match at
    /// or after the place the pane had when the bar was opened.
    fn diff_find_typed(&mut self) {
        let Some(kept_scroll) = self.diff_look.find.input.as_ref().map(|input| input.kept_scroll) else {
            return;
        };
        if let Some(scroll) = self.diff_on_screen_scroll() {
            *scroll = kept_scroll;
        }
        self.refresh_diff_find();
        let find = &self.diff_look.find;
        if find.matches.is_empty() {
            return;
        }
        let at = find.matches.partition_point(|found| (found.0 as usize) < kept_scroll);
        self.show_diff_match(at % find.matches.len());
    }

    /// `Esc` in the bar, or `Enter` on an empty one: the search and the
    /// place from before it was opened.
    fn cancel_diff_find(&mut self) {
        let Some(input) = self.diff_look.find.input.take() else {
            return;
        };
        self.diff_look.find.text = input.kept_text;
        if let Some(scroll) = self.diff_on_screen_scroll() {
            *scroll = input.kept_scroll;
        }
        self.refresh_diff_find();
    }

    /// A key while the bar is open. `true`: quit ghh (`Ctrl+C`).
    pub(crate) fn handle_diff_find_input(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('c') if ctrl => return true,
            KeyCode::Char('v') if ctrl => self.paste_from_clipboard(),
            KeyCode::Esc => self.cancel_diff_find(),
            KeyCode::Enter if self.diff_look.find.text.is_empty() => self.cancel_diff_find(),
            KeyCode::Enter => {
                self.diff_look.find.input = None;
                let text = self.diff_look.find.text.clone();
                self.input_history.add(InputKind::Find, &text);
            }
            KeyCode::Up | KeyCode::Down => {
                let earlier = self.input_history.entries(InputKind::Find);
                let find = &mut self.diff_look.find;
                let Some(input) = find.input.as_mut() else {
                    return false;
                };
                let walk = input.walk.get_or_insert_with(|| Walk::new(find.text.clone(), earlier));
                find.text = match walk.step(key.code == KeyCode::Up) {
                    Some(text) => text.to_string(),
                    None => walk.draft.clone(),
                };
                input.cursor = find.text.chars().count();
                self.diff_find_typed();
            }
            _ => {
                let find = &mut self.diff_look.find;
                let Some(input) = find.input.as_mut() else {
                    return false;
                };
                if edit_line(&mut find.text, &mut input.cursor, key) == LineEdit::Changed {
                    input.walk = None;
                    self.diff_find_typed();
                }
            }
        }
        false
    }

    /// Pasted text goes into the open bar, as one line.
    pub(crate) fn paste_diff_find(&mut self, text: &str) {
        let find = &mut self.diff_look.find;
        if let Some(input) = find.input.as_mut() {
            insert_text(&mut find.text, &mut input.cursor, text);
            input.walk = None;
            self.diff_find_typed();
        }
    }

    /// The keys of the search outside the bar. `Ctrl+F` and `]` / `[`
    /// act whenever a diff is on screen; `/`, `n` / `N` and `Z` only
    /// with the keys in the diff pane, where they mean the diff: in the
    /// other panes they stay what the view makes of them. `true`: the
    /// key was one of these.
    pub(crate) fn handle_diff_find_key(&mut self, key: KeyEvent) -> bool {
        if !self.find_view() || key.modifiers.contains(KeyModifiers::ALT) {
            return false;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let searched = !self.diff_look.find.text.is_empty();
        let in_pane = self.diff_pane_focused();
        match key.code {
            KeyCode::Char('f') if ctrl => self.open_diff_find(),
            _ if ctrl => return false,
            KeyCode::Char(']') if searched => self.hop_diff_match(true),
            KeyCode::Char('[') if searched => self.hop_diff_match(false),
            KeyCode::Char('/') if in_pane => self.open_diff_find(),
            KeyCode::Char('n') if in_pane && searched => self.hop_diff_match(true),
            KeyCode::Char('N') if in_pane && searched => self.hop_diff_match(false),
            // `Esc` first ends the search that is kept; the next one is
            // the view's own (the focus back to its list).
            KeyCode::Char('Z') | KeyCode::Esc if in_pane && searched => self.drop_diff_find(),
            KeyCode::Char('z') if in_pane && searched => self.toggle_diff_fold(),
            // The menu of the diff pane. The commit list has `.` on every
            // pane and opens it itself, with the entries of the commit.
            KeyCode::Char('.') if in_pane && !matches!(self.mode(), Mode::Normal) => {
                if let Some(pane) = self.diff_pane_rect() {
                    use crate::app::models::ContextMenuAction::{FindInDiff, GoToLine};
                    let menu = vec![FindInDiff, GoToLine];
                    self.open_context_menu(pane.x.saturating_add(1), pane.y.saturating_add(1), menu);
                }
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::features::staging::StagingState;

    /// The Staging view over a diff of 40 lines: `needle` in lines 5,
    /// 20 (twice, the second one far to the right) and 35. The pane
    /// showed 10 lines of 30 columns in its last frame.
    fn staging_app(name: &str) -> App {
        let dir = std::env::temp_dir().join(format!("ghh-find-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(dir.clone(), true);
        let _ = std::fs::remove_dir(&dir);
        app.nav.push(Mode::Staging);
        let mut staging = StagingState::from_files(&dir, Vec::new());
        staging.diff_lines = (0..40)
            .map(|line| match line {
                5 | 35 => format!("+line {line} with a needle"),
                20 => format!(" needle{}Needle", " ".repeat(60)),
                _ => format!(" line {line}"),
            })
            .collect();
        app.staging = Some(staging);
        (app.diff_look.columns, app.diff_look.lines_drawn) = (30, 10);
        app
    }

    fn press(app: &mut App, code: KeyCode) -> bool {
        app.process_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn type_text(app: &mut App, text: &str) {
        for letter in text.chars() {
            press(app, KeyCode::Char(letter));
        }
    }

    fn scroll(app: &App) -> usize {
        app.staging.as_ref().unwrap().diff_scroll
    }

    fn focus_diff(app: &mut App) {
        app.staging.as_mut().unwrap().focus = StagingFocus::Diff;
    }

    /// `/` in the diff pane opens the bar; each letter counts again and
    /// shows the first match from where the pane was; `Enter` keeps the
    /// search, `Esc` puts back what was there before.
    #[test]
    fn typing_in_the_bar_finds_as_it_is_typed() {
        let mut app = staging_app("typing");
        // In the file list `/` is not the search of the diff: it finds
        // a file there.
        press(&mut app, KeyCode::Char('/'));
        assert!(!app.diff_find_typing() && app.file_find_typing());
        press(&mut app, KeyCode::Esc);
        assert!(!app.file_find_typing());
        focus_diff(&mut app);
        app.staging.as_mut().unwrap().diff_scroll = 8;
        press(&mut app, KeyCode::Char('/'));
        assert!(app.diff_find_typing());

        // Letters that are keys elsewhere are text here: nothing quits,
        // no help opens.
        assert!(!press(&mut app, KeyCode::Char('q')));
        assert!(!press(&mut app, KeyCode::Char('h')));
        assert!(!app.show_help && app.diff_look.find.text == "qh");
        assert_eq!(app.diff_look.find.counter().as_deref(), Some("no match"));
        assert_eq!(scroll(&app), 8, "no match: the pane stays");
        press(&mut app, KeyCode::Backspace);
        press(&mut app, KeyCode::Backspace);

        // From line 8 on the first match is in line 20: three lines above it.
        type_text(&mut app, "needle");
        let find = &app.diff_look.find;
        assert_eq!(find.matches, [(5, 15, 21), (20, 1, 7), (20, 67, 73), (35, 16, 22)]);
        assert_eq!((find.current, scroll(&app)), (Some(1), 17));
        assert_eq!(find.counter().as_deref(), Some("match 2 / 4"));

        // A capital: case counts. The match is past the right border.
        press(&mut app, KeyCode::Home);
        press(&mut app, KeyCode::Delete);
        type_text(&mut app, "N");
        assert_eq!(app.diff_look.find.matches, [(20, 67, 73)]);
        assert!(app.diff_look.shift > 0 && app.diff_look.shift <= 67, "{}", app.diff_look.shift);

        // Esc: no search, as before the bar, and the pane where it was.
        press(&mut app, KeyCode::Esc);
        assert!(!app.diff_find_typing() && !app.diff_look.find.active());
        assert_eq!(scroll(&app), 8);

        // Enter keeps it; Esc in a bar opened later brings it back.
        press(&mut app, KeyCode::Char('/'));
        type_text(&mut app, "needle");
        press(&mut app, KeyCode::Enter);
        assert!(!app.diff_find_typing());
        assert_eq!(app.diff_look.find.text, "needle");
        press(&mut app, KeyCode::Char('/'));
        type_text(&mut app, "zz");
        press(&mut app, KeyCode::Esc);
        assert_eq!((app.diff_look.find.text.as_str(), app.diff_look.find.matches.len()), ("needle", 4));
        // Enter on an empty bar is Esc.
        press(&mut app, KeyCode::Char('/'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.diff_look.find.text, "needle");

        // Pasted text goes into the bar as one line.
        press(&mut app, KeyCode::Char('/'));
        app.handle_paste("with\n a".into());
        assert_eq!(app.diff_look.find.text, "with a");
        assert_eq!(app.diff_look.find.matches.len(), 2);
    }

    /// `n` / `N` in the diff pane and `]` / `[` from any pane go from
    /// match to match, around the ends, and say so; a match the pane
    /// shows already does not move it. `Z` drops the search.
    #[test]
    fn hopping_goes_around_the_ends() {
        let mut app = staging_app("hop");
        focus_diff(&mut app);
        press(&mut app, KeyCode::Char('/'));
        type_text(&mut app, "needle");
        press(&mut app, KeyCode::Enter);
        // Typing went to the first match: line 5 of a pane at line 0,
        // which shows it already.
        assert_eq!((app.diff_look.find.current, scroll(&app)), (Some(0), 0));

        press(&mut app, KeyCode::Char('n'));
        assert_eq!((app.diff_look.find.current, scroll(&app)), (Some(1), 17));
        // The second match of line 20 is far right: sideways, not down.
        press(&mut app, KeyCode::Char('n'));
        assert_eq!((app.diff_look.find.current, scroll(&app)), (Some(2), 17));
        assert!(app.diff_look.shift > 0);
        press(&mut app, KeyCode::Char('n'));
        assert_eq!((app.diff_look.find.current, scroll(&app)), (Some(3), 32));
        assert_eq!(app.diff_look.shift, 0, "back to the first column");
        assert_eq!(app.diff_look.find.note, None);
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.diff_look.find.current, Some(0));
        assert_eq!(app.diff_look.find.note, Some("went on from the top"));
        press(&mut app, KeyCode::Char('N'));
        assert_eq!(app.diff_look.find.current, Some(3));
        assert_eq!(app.diff_look.find.note, Some("went on from the end"));

        // With the keys in the file list, n is the list's; ] and [ hop.
        app.staging.as_mut().unwrap().focus = StagingFocus::FileList;
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.diff_look.find.current, Some(3));
        press(&mut app, KeyCode::Char('['));
        assert_eq!(app.diff_look.find.current, Some(2));
        press(&mut app, KeyCode::Char(']'));
        assert_eq!(app.diff_look.find.current, Some(3));
        press(&mut app, KeyCode::Char('Z'));
        assert!(app.diff_look.find.active(), "Z in the list is not the diff's");

        focus_diff(&mut app);
        press(&mut app, KeyCode::Char('Z'));
        assert!(!app.diff_look.find.active() && app.diff_look.find.matches.is_empty());
        // Without a search n is not taken.
        assert!(!app.handle_diff_find_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE)));
    }

    /// Another text in the pane (another file, another commit): the
    /// search stays, its matches are those of the new text, and the
    /// first hop goes from where the pane is.
    #[test]
    fn another_diff_is_counted_again() {
        let mut app = staging_app("recount");
        focus_diff(&mut app);
        press(&mut app, KeyCode::Char('/'));
        type_text(&mut app, "needle");
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.diff_look.find.current, Some(1));

        let staging = app.staging.as_mut().unwrap();
        staging.diff_lines = lines(&["a", "needle", "b", "c", "needle needle"]);
        staging.diff_scroll = 2;
        app.refresh_diff_look();
        let find = &app.diff_look.find;
        assert_eq!(find.matches, [(1, 0, 6), (4, 0, 6), (4, 7, 13)]);
        assert_eq!((find.current, find.counter().as_deref()), (None, Some("3 matches")));
        assert_eq!(scroll(&app), 2, "counting does not move the pane");
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.diff_look.find.current, Some(1), "the first one from line 2 on");
        // Back: the last one above the top line.
        app.diff_look.find.current = None;
        press(&mut app, KeyCode::Char('N'));
        assert_eq!(app.diff_look.find.current, Some(0));
    }

    /// Folded: each run of matching lines with two lines around it,
    /// the header of its file before it, a row for what is left out;
    /// runs that touch are one. The matches are lines of the fold.
    #[test]
    fn a_diff_is_folded_to_the_lines_around_its_matches() {
        let mut text: Vec<String> = (0..30).map(|line| format!(" line {line}")).collect();
        text[0] = "diff --git a/a.rs b/a.rs".into();
        text[15] = "diff --git a/b.rs b/b.rs".into();
        for line in [7, 9, 22] {
            text[line] = format!("+needle {line}");
        }
        text[28] = "diff --git a/c.rs b/c.rs".into();
        let (fold, matches) = fold_lines(&text, &find_matches(&text, "needle").0);
        assert_eq!(
            fold.lines,
            [
                "diff --git a/a.rs b/a.rs",
                "\u{22ef} 4 lines",
                " line 5",
                " line 6",
                "+needle 7",
                " line 8",
                "+needle 9",
                " line 10",
                " line 11",
                "\u{22ef} 3 lines",
                "diff --git a/b.rs b/b.rs",
                "\u{22ef} 4 lines",
                " line 20",
                " line 21",
                "+needle 22",
                " line 23",
                " line 24",
                "\u{22ef} 5 lines",
            ]
        );
        assert_eq!(fold.origin, [0, 5, 5, 6, 7, 8, 9, 10, 11, 15, 15, 20, 20, 21, 22, 23, 24, 29]);
        assert_eq!(matches, [(4, 1, 7), (6, 1, 7), (14, 1, 7)]);
        // The Files column counts by the lines of the whole text.
        let files = crate::app::models::parse_diff_files(&text);
        let find = DiffFind { text: "needle".into(), matches: matches.clone(), fold: Some(fold.clone()), ..Default::default() };
        assert_eq!(find.per_file(&files, None), [2, 1, 0]);
        assert!(fold.is_of(&text) && !fold.is_of(&text[1..]));
        // A match in a file header, at the very start and the very end.
        let (fold, matches) = fold_lines(&text, &find_matches(&text, "git").0);
        assert_eq!(fold.lines.len(), 3 + 1 + 5 + 1 + 4);
        assert_eq!(matches.iter().map(|found| found.0).collect::<Vec<_>>(), [0, 6, 12]);
        // Nothing found: nothing shown but what is left out.
        assert_eq!(fold_lines(&text, &[]).0.lines, ["\u{22ef} 30 lines"]);
    }

    /// `z` in the diff pane folds the diff to its matches and unfolds
    /// it at the line the pane was at; hopping works in both; a new
    /// text stays folded; the bar and `Z` unfold.
    #[test]
    fn z_shows_only_the_matching_lines_and_all_lines_again() {
        let mut app = staging_app("fold");
        focus_diff(&mut app);
        // No search: z is not the diff's.
        assert!(!app.handle_diff_find_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE)));
        press(&mut app, KeyCode::Char('/'));
        type_text(&mut app, "needle");
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('n'));
        assert_eq!((app.diff_look.find.current, scroll(&app)), (Some(1), 17));

        press(&mut app, KeyCode::Char('z'));
        let find = &app.diff_look.find;
        let fold = find.fold.as_ref().expect("folded");
        // 3..=7, 18..=22, 33..=37 with a row for each of the four gaps.
        assert_eq!(fold.lines.len(), 15 + 4);
        assert_eq!(find.matches.iter().map(|found| found.0).collect::<Vec<_>>(), [3, 9, 9, 15]);
        assert_eq!(find.current, Some(1), "the current match stays");
        // The pane was at line 17: the gap before line 18 stands for it.
        assert_eq!((scroll(&app), find.origin_line(scroll(&app))), (6, 18));
        press(&mut app, KeyCode::Char('n'));
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.diff_look.find.current, Some(3));

        // Scrolled past the folded text by a view that knows the whole one.
        app.staging.as_mut().unwrap().diff_scroll = 30;
        app.refresh_diff_look();
        assert_eq!(scroll(&app), 18);
        app.staging.as_mut().unwrap().diff_scroll = 14;
        press(&mut app, KeyCode::Char('z'));
        assert!(app.diff_look.find.fold.is_none());
        assert_eq!(scroll(&app), 34, "the line the folded pane was at");
        assert_eq!(app.diff_look.find.matches.len(), 4);
        assert_eq!(app.diff_look.find.current, Some(3));

        // Another text while folded: folded again, from its top.
        press(&mut app, KeyCode::Char('z'));
        let staging = app.staging.as_mut().unwrap();
        staging.diff_lines = lines(&["a", "b", "c", "d", "needle", "e", "f", "g", "h"]);
        app.refresh_diff_look();
        let find = &app.diff_look.find;
        assert_eq!(find.fold.as_ref().unwrap().lines.len(), 1 + 5 + 1);
        assert_eq!((find.matches.as_slice(), scroll(&app)), (&[(3, 0, 6)][..], 0));

        // The bar is typed into the whole text.
        press(&mut app, KeyCode::Char('/'));
        assert!(app.diff_look.find.fold.is_none());
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.diff_look.find.matches, [(4, 0, 6)]);
        press(&mut app, KeyCode::Char('z'));
        app.staging.as_mut().unwrap().diff_scroll = 3;
        // `Esc` drops a search that is kept, as `Z` does: the view stays.
        press(&mut app, KeyCode::Esc);
        assert!(!app.diff_look.find.active() && app.diff_look.find.fold.is_none());
        assert_eq!(scroll(&app), 4, "unfolded where it was");
        assert!(matches!(app.mode(), Mode::Staging), "Esc did not leave the view");
    }

    /// `Ctrl+F` opens the bar from any pane and gives the keys to the
    /// diff pane; "Find in diff" of the menu does the same. `↑` brings
    /// back what was typed before it.
    #[test]
    fn ctrl_f_and_the_menu_open_the_bar() {
        let mut app = staging_app("ctrl-f");
        app.process_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        assert!(app.diff_find_typing());
        assert!(app.diff_pane_focused());
        press(&mut app, KeyCode::Esc);

        // `.` in the diff pane of a view without a menu of its own.
        press(&mut app, KeyCode::Char('.'));
        let menu = app.context_menu.as_ref().expect("the menu of the diff pane");
        use crate::app::models::ContextMenuAction::{FindInDiff, GoToLine};
        assert_eq!(menu.actions, [FindInDiff, GoToLine]);
        press(&mut app, KeyCode::Enter);
        assert!(app.context_menu.is_none() && app.diff_find_typing());

        // A walk through what was typed: the draft comes back at its end.
        type_text(&mut app, "ne");
        app.diff_look.find.input.as_mut().unwrap().walk =
            Some(Walk::new("ne".into(), vec!["needle".into(), "line".into()]));
        press(&mut app, KeyCode::Up);
        assert_eq!((app.diff_look.find.text.as_str(), app.diff_look.find.matches.len()), ("needle", 4));
        press(&mut app, KeyCode::Up);
        assert_eq!(app.diff_look.find.text, "line");
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        assert_eq!(app.diff_look.find.text, "ne");
    }

    /// The commit list: `/` is the search of the commits in every pane
    /// but the patch, where it is the search of the diff.
    #[test]
    fn slash_in_the_commit_list_depends_on_the_pane() {
        let dir = std::env::temp_dir().join(format!("ghh-find-list-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(dir.clone(), true);
        let _ = std::fs::remove_dir(&dir);
        app.show_commit_diff = true;
        press(&mut app, KeyCode::Char('/'));
        assert!(matches!(app.mode(), Mode::Search) && !app.diff_find_typing());
        press(&mut app, KeyCode::Esc);
        app.commit_list_focus = CommitListFocus::Diff;
        press(&mut app, KeyCode::Char('/'));
        assert!(matches!(app.mode(), Mode::Normal) && app.diff_find_typing());
        press(&mut app, KeyCode::Esc);
        // No diff pane: nothing to search, the key is the list's again.
        app.show_commit_diff = false;
        press(&mut app, KeyCode::Char('/'));
        assert!(matches!(app.mode(), Mode::Search));
    }

    fn lines(text: &[&str]) -> Vec<String> {
        text.iter().map(|line| line.to_string()).collect()
    }

    /// Small letters find either case, a capital makes case count; a
    /// tab is four columns, as it is drawn; occurrences do not overlap.
    #[test]
    fn matches_are_columns_of_the_drawn_line_with_smart_case() {
        let text = lines(&["+let Scroll = scroll;", "\tscroll", "aaaa", "nothing"]);
        assert_eq!(find_matches(&text, "scroll").0, [(0, 5, 11), (0, 14, 20), (1, 4, 10)]);
        assert_eq!(find_matches(&text, "Scroll").0, [(0, 5, 11)]);
        assert_eq!(find_matches(&text, "aa").0, [(2, 0, 2), (2, 2, 4)]);
        assert_eq!(find_matches(&text, "").0, []);
        assert_eq!(find_matches(&text, "zzz"), (Vec::new(), false));
        // Not ASCII, in the line or in the text searched: by character.
        let wide = lines(&["žalia Žolė žolė", "plain zole"]);
        assert_eq!(find_matches(&wide, "žolė").0, [(0, 6, 10), (0, 11, 15)]);
        assert_eq!(find_matches(&wide, "Žolė").0, [(0, 6, 10)]);
        assert_eq!(find_matches(&wide, "OL").0, []);
        assert_eq!(find_matches(&wide, "ol").0, [(0, 7, 9), (0, 12, 14), (1, 7, 9)]);
        // A picture is not text.
        let picture = lines(&[&format!("{}abcabc", crate::git::binary::PICTURE_ROW), "abc"]);
        assert_eq!(find_matches(&picture, "abc").0, [(1, 0, 3)]);
    }

    /// What a letter typed into the bar costs on a large diff: run with
    /// `cargo test --release bench_find_in_a_large_diff -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn bench_find_in_a_large_diff() {
        for count in [10_000usize, 100_000, 1_000_000] {
            let text: Vec<String> = (0..count)
                .map(|line| format!("+    let value_{line} = compute(self.entries.get({line}), other);"))
                .collect();
            for needle in ["e", "entries", "nowhere"] {
                let start = std::time::Instant::now();
                let (found, more) = find_matches(&text, needle);
                println!(
                    "{count:>9} lines, `{needle}`: {:>8.2} ms, {} matches{}",
                    start.elapsed().as_secs_f64() * 1000.0,
                    found.len(),
                    if more { " (capped)" } else { "" }
                );
            }
        }
    }

    #[test]
    fn the_matches_of_a_line_and_the_counter() {
        let mut find = DiffFind::default();
        assert_eq!(find.counter(), None);
        find.text = "x".into();
        assert_eq!(find.counter().as_deref(), Some("no match"));
        find.matches = vec![(0, 1, 2), (2, 0, 1), (2, 5, 6), (7, 0, 1)];
        assert_eq!(find.on_line(2), [(2, 0, 1), (2, 5, 6)]);
        assert!(find.on_line(1).is_empty() && find.on_line(9).is_empty());
        assert_eq!(find.counter().as_deref(), Some("4 matches"));
        find.current = Some(2);
        find.more = true;
        assert_eq!(find.counter().as_deref(), Some("match 3 / 4+"));

        // Files of the patch start at lines 0, 2 and 6.
        let file = |diff_line| crate::app::models::CommitDiffFile {
            path: String::new(),
            status: 'M',
            diff_line,
            additions: 0,
            deletions: 0,
        };
        let files = [file(0), file(2), file(6)];
        assert_eq!(find.per_file(&files, None), [1, 2, 1]);
        // One file picked: the text searched is its part alone.
        assert_eq!(find.per_file(&files, Some(1)), [0, 4, 0]);
        find.text.clear();
        assert!(find.per_file(&files, None).is_empty());
    }
}

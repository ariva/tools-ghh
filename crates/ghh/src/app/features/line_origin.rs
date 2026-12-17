//! Where a line of a diff comes from: a line is marked in the diff pane
//! of the commit list, `Enter` goes to the commit that wrote it before,
//! `M` comes back. The menu of a diff does the same for the line under
//! the pointer, in staging too. git looks for the commit beside the UI
//! (`git::LineOriginSearch`).

use crate::app::App;
use crate::app::features::working_tree::WORKING_TREE_KEY;
use crate::app::models::{CommitListFocus, VisibleRow};
use crate::git::{self, Before, LineOrigin};
use crate::ui::screens::diff::line_numbers;
use crate::ui::screens::diff_words::replaced_line;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// Lines kept above the line gone to, as above a match of the find bar.
const ROWS_ABOVE: usize = 3;

/// The marked line of the diff of one row of the commit list.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LineMark {
    /// Whose diff it is (`selected_diff_key`).
    key: String,
    /// The line in the whole diff, also while one file is picked.
    line: usize,
    /// Its text: the diff of the uncommitted changes is read again and
    /// again, and the mark must not end up on another line.
    text: String,
}

/// Where a jump (`m`, or `Enter` on a marked line) started: what `M`
/// returns to.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct JumpFrom {
    /// The commit, or the key of the uncommitted changes.
    pub key: String,
    /// The jump started at a line of its diff: the file that was picked,
    /// and the place of the line in the whole diff.
    pub line: Option<(Option<String>, usize)>,
}

/// A jump that waits for the diff of its commit to be read.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Landing {
    key: String,
    /// The file to pick; `None`: all files.
    file: Option<String>,
    place: Place,
}

#[derive(Debug, Clone, PartialEq)]
enum Place {
    /// The line with this number in the file after the change.
    Number(usize),
    /// The line at this place of the whole diff.
    Index(usize),
}

/// The search for the origin of a line that git is working on.
pub struct LineOriginJob {
    search: git::LineOriginSearch,
    pub started: std::time::Instant,
    /// The line searched for, as the status line names it.
    pub what: String,
    /// The result is shown only where it was asked for: in this view …
    view: usize,
    /// … and with this row selected.
    from: JumpFrom,
}

/// The next line from `from` on (`down`), or the last one before it, that
/// is a line of a file: no header, no note.
fn file_line(lines: &[String], from: usize, down: bool) -> Option<usize> {
    const STEP: usize = 500;
    let mut edge = from.min(lines.len());
    loop {
        let (start, end) = match down {
            true => (edge, (edge + STEP).min(lines.len())),
            false => (edge.saturating_sub(STEP), edge),
        };
        if start >= end {
            return None;
        }
        let numbers = line_numbers(lines, start, end);
        let numbered = |pair: &(Option<usize>, Option<usize>)| pair.0.or(pair.1).is_some();
        let found = if down { numbers.iter().position(numbered) } else { numbers.iter().rposition(numbered) };
        if let Some(found) = found {
            return Some(start + found);
        }
        edge = if down { end } else { start };
    }
}

/// Where the line `at` of a diff is looked up.
#[derive(Debug, PartialEq)]
struct Asked {
    path: String,
    line: usize,
    /// The file is new: `line` is in it, not in the file before.
    new_file: bool,
}

/// The line `at` of a diff as it was before the change: the file and its
/// line there. For an added line the removed one it took the place of.
/// `None`: nothing was there before.
fn line_before(lines: &[String], at: usize) -> Option<Asked> {
    let numbers = |at: usize| line_numbers(lines, at, at + 1).first().copied().unwrap_or((None, None));
    let header = lines[..at].iter().rposition(|line| line.starts_with("diff --git "))?;
    let header = || lines[header..at].iter().take_while(|line| !line.starts_with("@@"));
    // git puts a tab after a path with blanks in it.
    let path = |start: &str| header().find_map(|line| Some(line.strip_prefix(start)?.trim_end_matches('\t').to_string()));
    let (old, new) = numbers(at);
    if let Some(line) = old.or_else(|| numbers(replaced_line(lines, at)?).0) {
        return Some(Asked { path: path("--- a/")?, line, new_file: false });
    }
    let new_file = header().any(|line| line.starts_with("new file mode"));
    Some(Asked { path: path("+++ b/").filter(|_| new_file)?, line: new?, new_file })
}

/// git writes a file name with other than ASCII characters in quotes,
/// the characters as octal numbers.
// ponytail: such a name is not read, here as in `parse_diff_files`; a
// reader of these names belongs there, and this check goes with it.
fn name_in_quotes(lines: &[String], at: usize) -> bool {
    let header = lines[..at].iter().rfind(|line| line.starts_with("diff --git "));
    header.is_some_and(|line| line.starts_with("diff --git \"") || line.ends_with('"'))
}

fn short(hash: &str) -> &str {
    &hash[..7.min(hash.len())]
}

impl App {
    // ── App impl: the marked line ────────────────

    /// The marked line of the diff on screen, as a place in the whole
    /// diff. `None`: no mark, or it belongs to another diff.
    pub(crate) fn marked_line(&self) -> Option<usize> {
        let mark = self.line_mark.as_ref()?;
        let lines = self.commit_diff_cache.get(self.selected_diff_key()?)?;
        let there = self.selected_diff_key() == Some(mark.key.as_str()) && lines.get(mark.line) == Some(&mark.text);
        (there && self.shown_diff_range()?.contains(&mark.line)).then_some(mark.line)
    }

    /// What the diff pane of the commit list draws in its column for the
    /// mark: the marked line while the pane has the keys, else nothing.
    /// `None`: no such column, the diff is folded or not read yet.
    pub(crate) fn line_mark_column(&self) -> Option<(usize, usize)> {
        let lines = self.shown_diff_lines()?;
        if self.diff_look.find.folded(lines).is_some() {
            return None;
        }
        let focused = self.commit_list_focus == CommitListFocus::Diff;
        let marked = self.marked_line().filter(|_| focused).zip(self.shown_diff_range());
        Some(marked.map_or((0, 0), |(line, range)| (line - range.start, line - range.start + 1)))
    }

    /// Mark the line `line` of the lines shown; `None` takes the mark off.
    fn mark_line(&mut self, line: Option<usize>) {
        self.line_mark = line.and_then(|line| {
            let text = self.shown_diff_lines()?.get(line)?.clone();
            let line = self.shown_diff_range()?.start + line;
            Some(LineMark { key: self.selected_diff_key()?.to_string(), line, text })
        });
    }

    /// A click into the diff pane of the commit list marks the line under
    /// it; one on a header or under the text takes the mark off.
    pub(crate) fn click_in_commit_diff(&mut self, row: u16) {
        let line = self.diff_pane_rect().and_then(|pane| {
            let row = row.checked_sub(pane.y + 1).filter(|_| row + 1 < pane.bottom())?;
            let lines = self.shown_diff_lines()?;
            if self.diff_look.find.folded(lines).is_some() {
                return None;
            }
            let line = crate::ui::screens::diff::line_at(lines, self.commit_diff_scroll, pane, &self.diff_look, row)?;
            (file_line(lines, line, true) == Some(line)).then_some(line)
        });
        self.mark_line(line);
    }

    /// Move the mark to the next / previous line of a file; without a
    /// mark on screen, to the first / last one shown.
    fn move_line_mark(&mut self, down: bool) {
        self.unfold_diff();
        let marked = self.marked_line().zip(self.shown_diff_range()).map(|(line, range)| line - range.start);
        let drawn = self.diff_look.lines_drawn.max(1);
        let Some(lines) = self.shown_diff_lines() else {
            return;
        };
        let top = self.commit_diff_scroll.min(lines.len().saturating_sub(1));
        let bottom = top + drawn;
        let from = match marked.filter(|line| (top..bottom).contains(line)) {
            Some(line) => if down { line + 1 } else { line },
            None => if down { top } else { bottom },
        };
        let Some(to) = file_line(lines, from, down) else {
            return;
        };
        if to < top {
            self.commit_diff_scroll = to;
        } else if to >= bottom {
            // Wrapped lines take more rows than one: to the top, so that
            // the line is in view whatever the rows above it take.
            self.commit_diff_scroll = if self.diff_look.wrap { to } else { to + 1 - drawn };
        }
        self.clear_text_selection();
        self.mark_line(Some(to));
    }

    /// Keys of the commit list that are about the marked line and the
    /// jumps from it. `true`: the key was one of them.
    pub(crate) fn handle_line_mark_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) {
            return false;
        }
        if key.code == KeyCode::Esc && self.stop_line_origin() {
            return true;
        }
        if self.commit_list_focus != CommitListFocus::Diff || !self.show_commit_diff {
            return false;
        }
        let shifted = key.modifiers.contains(KeyModifiers::SHIFT);
        let marked = self.marked_line();
        match key.code {
            KeyCode::Down | KeyCode::Up if shifted || marked.is_some() => self.move_line_mark(key.code == KeyCode::Down),
            KeyCode::Char(step @ ('j' | 'k')) if marked.is_some() => self.move_line_mark(step == 'j'),
            KeyCode::Esc if marked.is_some() => self.line_mark = None,
            KeyCode::Enter if !shifted && marked.is_some() => {
                if let Some(line) = marked {
                    self.find_line_origin(line);
                }
            }
            KeyCode::Char('M') => self.jump_back(),
            _ => return false,
        }
        true
    }

    // ── App impl: the search and the jump ────────────────

    /// The line of the diff a menu was opened on (`row` rows under the
    /// top of the pane), as a place in the whole diff, where its origin
    /// can be looked for: in the commit list and in staging.
    pub(crate) fn origin_line_at(&self, shown_line: usize) -> Option<usize> {
        let line = match self.current_view()? {
            1 => shown_line + self.shown_diff_range()?.start,
            5 => shown_line,
            _ => return None,
        };
        let lines = self.diff_whole_lines()?;
        (file_line(lines, line, true) == Some(line)).then_some(line)
    }

    /// Start looking for the commit that wrote line `line` of the whole
    /// diff on screen before the change the diff shows.
    pub(crate) fn find_line_origin(&mut self, line: usize) {
        self.line_origin_job = None;
        if self.history_loading {
            return self.say_in_staging("History still loading. Wait before looking for the origin of a line.".into());
        }
        let Some(view) = self.current_view() else {
            return;
        };
        let (key, before) = match (&self.staging, self.selected_diff_key()) {
            (Some(staging), _) => match staging.selected_file().map(|file| &file.stage_state) {
                Some(git::StageState::Staged) => (WORKING_TREE_KEY.to_string(), Before::Head),
                _ => (WORKING_TREE_KEY.to_string(), Before::Index),
            },
            (None, Some(WORKING_TREE_KEY)) => {
                let staged = self.working_tree.section_of(line) == "staged";
                (WORKING_TREE_KEY.to_string(), if staged { Before::Head } else { Before::Index })
            }
            (None, Some(hash)) => (hash.to_string(), Before::Commit(hash.to_string())),
            (None, None) => return,
        };
        let Some(found) = self.diff_whole_lines().map(|lines| line_before(lines, line)) else {
            return;
        };
        if found.is_none() && self.diff_whole_lines().is_some_and(|lines| name_in_quotes(lines, line)) {
            return self.say_in_staging("The name of this file is in quotes in the diff: ghh cannot follow its lines.".into());
        }
        // A new file can be a renamed one: git knows, for a commit.
        let (asked, before) = match (found, before) {
            (Some(asked), Before::Commit(hash)) if asked.new_file => (asked, Before::Renamed(hash)),
            (Some(asked), before) if !asked.new_file => (asked, before),
            _ => return self.say_in_staging(self.nothing_before(&key)),
        };
        let Asked { path, line: number, .. } = asked;
        match git::LineOriginSearch::start(&self.repo_path, &before, &path, number) {
            Ok(search) => {
                let picked = self.picked_diff_path().map(str::to_string);
                let from = JumpFrom { key, line: (view == 1).then_some((picked, line)) };
                let what = format!("{path}:{number}");
                self.line_origin_job = Some(LineOriginJob { search, started: std::time::Instant::now(), what, view, from });
                self.status_message = None;
            }
            Err(err) => self.say_in_staging(format!("Error: {err}")),
        }
    }

    fn nothing_before(&self, key: &str) -> String {
        let back = if self.jumps.is_empty() { "" } else { " M: back" };
        match key {
            WORKING_TREE_KEY => format!("This line is not committed yet: nothing before it.{back}"),
            hash => format!("This line is new in {}: nothing before it.{back}", short(hash)),
        }
    }

    /// `Esc`: stop git. `false`: no such search runs.
    pub(crate) fn stop_line_origin(&mut self) -> bool {
        let stopped = self.line_origin_job.take().is_some();
        if stopped {
            self.say_in_staging("Stopped looking for the origin of the line.".into());
        }
        stopped
    }

    /// Once per main loop turn: go to the commit git has found. Not under
    /// a popup, a menu or a bar that is typed into: it waits for them. Where
    /// the user has gone on to another row or view it is only said.
    pub(crate) fn maybe_finish_line_origin(&mut self) {
        self.land_on_line();
        let Some(view) = self.current_view() else {
            return;
        };
        let typing = self.diff_look.go.is_some() || self.diff_find_typing() || self.file_find_typing();
        if typing || self.context_menu.is_some() {
            return;
        }
        let Some(result) = self.line_origin_job.as_ref().and_then(|job| job.search.take()) else {
            return;
        };
        let Some(job) = self.line_origin_job.take() else {
            return;
        };
        let origin = match result {
            Ok(Some(origin)) if origin.hash == job.from.key => {
                return self.say_in_staging(self.nothing_before(&job.from.key));
            }
            Ok(Some(origin)) => origin,
            Ok(None) => return self.say_in_staging(self.nothing_before(WORKING_TREE_KEY)),
            Err(err) => return self.say_in_staging(format!("Error: {err}")),
        };
        let stayed = view == job.view && (view != 1 || self.selected_diff_key() == Some(job.from.key.as_str()));
        match stayed {
            true => self.jump_to_origin(origin, job.from),
            false => {
                self.say_in_staging(format!("{} was written by {}.", job.what, short(&origin.hash)));
            }
        }
    }

    fn jump_to_origin(&mut self, origin: LineOrigin, from: JumpFrom) {
        let written_by = short(&origin.hash).to_string();
        let Some(commit) = self.commit_position(&origin.hash) else {
            return self.say_in_staging(format!("{written_by} wrote this line; it is not in the commit list."));
        };
        self.switch_view_to(1);
        let Ok(note) = self.reveal_and_select_commit(commit) else {
            self.status_message = Some(format!("{written_by} wrote this line; it is not in the current view."));
            return;
        };
        let here = self.commit_path_of(&from);
        let renamed = match here.is_some_and(|path| path != origin.path) {
            true => format!(" in {}, renamed since", origin.path),
            false => String::new(),
        };
        let note = note.map(|note| format!(" ({note})")).unwrap_or_default();
        self.jumps.push(from);
        self.show_line(Landing { key: origin.hash, file: Some(origin.path), place: Place::Number(origin.line) });
        self.status_message =
            Some(format!("{written_by} wrote this line{renamed}{note}. Enter: further back  M: back"));
    }

    /// The file, as it is named now, of the line a jump starts from.
    fn commit_path_of(&self, from: &JumpFrom) -> Option<String> {
        let (_, line) = from.line.as_ref()?;
        let lines = self.commit_diff_cache.get(&from.key)?;
        crate::app::models::parse_diff_files(lines.get(..*line)?).pop().map(|file| file.path)
    }

    /// The selected row was jumped to: its diff gets the keys, and the
    /// line is marked as soon as the diff is read.
    fn show_line(&mut self, landing: Landing) {
        if !self.show_commit_diff {
            self.toggle_commit_diff();
        }
        self.commit_list_focus = CommitListFocus::Diff;
        self.commit_diff_scroll = 0;
        self.commit_diff_info_scroll = 0;
        self.line_mark = None;
        // A file search that is kept picks its file in every commit the
        // cursor comes to: not here, the line has its own.
        self.searched_file_picked = Some((landing.key.clone(), self.search.active_file_patterns.clone()));
        self.landing = Some(landing);
        self.schedule_selected_stats_load();
        self.land_on_line();
    }

    /// The second half of a jump: pick the file and mark the line, once
    /// the diff is there. Dropped when another row was selected meanwhile.
    fn land_on_line(&mut self) {
        let Some(landing) = self.landing.take() else {
            return;
        };
        if self.selected_diff_key() != Some(landing.key.as_str()) {
            return;
        }
        if !self.commit_diff_file_cache.contains_key(&landing.key) {
            self.landing = Some(landing);
            return;
        }
        self.unfold_diff();
        match &landing.file {
            Some(path) => self.select_files_path(path),
            None => self.select_files_row(0),
        }
        // Its file is not in the diff by this name: the number alone would
        // be a line of any file.
        if landing.file.is_some() && landing.file.as_deref() != self.landed_path() {
            return;
        }
        let (Some(lines), Some(range)) = (self.shown_diff_lines(), self.shown_diff_range()) else {
            return;
        };
        let line = match landing.place {
            Place::Index(line) => line.checked_sub(range.start).filter(|line| *line < lines.len()),
            Place::Number(number) => {
                line_numbers(lines, 0, lines.len()).iter().position(|(_, new)| *new == Some(number))
            }
        };
        if let Some(line) = line {
            self.commit_diff_scroll = line.saturating_sub(ROWS_ABOVE);
            self.mark_line(Some(line));
        }
    }

    /// The file the diff pane shows: the one picked, or the only one.
    fn landed_path(&self) -> Option<&str> {
        self.picked_diff_path().or_else(|| match self.commit_diff_file_cache.get(self.selected_diff_key()?)?.as_slice() {
            [file] => Some(file.path.as_str()),
            _ => None,
        })
    }

    /// `M`: back to where the last jump started, one step a press. Views
    /// and filters the jump left stay left; the commit is selected in the
    /// view as it is now.
    pub(crate) fn jump_back(&mut self) {
        let Some(from) = self.jumps.pop() else {
            self.status_message = Some(
                "Nothing to return to: m jumps to a merge, Enter on a marked line of a diff to the commit before.".into(),
            );
            return;
        };
        let said = if from.key == WORKING_TREE_KEY {
            let Some(row) = self.visible.iter().position(|row| matches!(row, VisibleRow::WorkingTree)) else {
                self.status_message = Some("The uncommitted changes the jump started from are gone.".into());
                return;
            };
            self.list_state.select(Some(row));
            "Back to the uncommitted changes".to_string()
        } else {
            let Some(commit) = self.commit_position(&from.key) else {
                self.status_message = Some("The commit the jump started from is no longer in the list.".into());
                return;
            };
            let Ok(note) = self.reveal_and_select_commit(commit) else {
                self.status_message = Some("The commit the jump started from is not in the current view.".into());
                return;
            };
            let commit = &self.commits[commit];
            let suffix = note.map(|note| format!(" ({note})")).unwrap_or_default();
            format!("Back to {} {}{suffix}", commit.short_hash(), commit.message)
        };
        match from.line {
            Some((file, line)) => self.show_line(Landing { key: from.key, file, place: Place::Index(line) }),
            None => self.schedule_selected_stats_load(),
        }
        self.status_message = Some(said);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::features::commit_list::testing::screen;
    use crate::git::refs::testing::{repo, run};
    use std::path::{Path, PathBuf};

    /// Lines no commit changes: git sees a rename in a file that keeps
    /// most of its text.
    fn file(top: &str, end: &str) -> String {
        let same: String = (0..20).map(|n| format!("same {n}\n")).collect();
        format!("{top}{same}{end}")
    }

    fn commit(dir: &Path, file: &str, text: &str, message: &str) -> String {
        std::fs::write(dir.join(file), text).unwrap();
        run(dir, &["add", "-A"]);
        run(dir, &["commit", "-qm", message]);
        git::head_commit_hash(dir).unwrap()
    }

    /// Three commits of one file (renamed by the last, which also has a
    /// second file), and the app on the newest with its diff read.
    fn app(name: &str) -> (App, PathBuf, [String; 3]) {
        let dir = repo(&format!("line-origin-{name}"));
        let first = commit(&dir, "old.rs", &file("one\nlimit = 50;\nthree\nfour\nfive\nsix\n", ""), "first");
        let second = commit(&dir, "old.rs", &file("zero\none\nlimit = 100;\nthree\nfour\nfive\nsix\n", ""), "second");
        run(&dir, &["mv", "old.rs", "new.rs"]);
        std::fs::write(dir.join("a.rs"), "another file\n").unwrap();
        let third = commit(&dir, "new.rs", &file("zero\none\nlimit = 100;\nthree\nfour\nfive\nsix\n", "seven\n"), "third");
        let mut app = App::new(dir.clone(), true);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        app.replace_commits(git::load_commits(&dir, app.commit_sort).unwrap());
        app.show_commit_diff = true;
        select(&mut app, &third);
        screen(&mut app, 120, 40);
        (app, dir, [first, second, third])
    }

    fn select(app: &mut App, hash: &str) {
        let commit = app.commit_position(hash).unwrap();
        app.select_commit_idx(commit);
        app.load_selected_stats();
    }

    fn press(app: &mut App, code: KeyCode) {
        app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    /// Turns of the main loop until git has answered and the diff is read.
    fn settle(app: &mut App) {
        let started = std::time::Instant::now();
        while (app.line_origin_job.is_some() || app.landing.is_some()) && started.elapsed().as_secs() < 20 {
            app.load_selected_stats();
            app.maybe_finish_line_origin();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(app.line_origin_job.is_none() && app.landing.is_none());
        screen(app, 120, 40);
    }

    fn mark(app: &mut App, text: &str) {
        app.commit_list_focus = CommitListFocus::Diff;
        let line = app.shown_diff_lines().unwrap().iter().position(|line| line == text).unwrap();
        app.mark_line(Some(line));
    }

    fn marked(app: &App) -> &str {
        &app.diff_whole_lines().unwrap()[app.marked_line().expect("a mark")]
    }

    fn said(app: &App) -> &str {
        app.status_message.as_deref().unwrap_or("")
    }

    fn at(app: &App) -> &str {
        &app.selected_commit().unwrap().hash
    }

    /// `Enter` goes back commit by commit, through the rename; an added
    /// line follows the one it took the place of. `M` returns a step at a
    /// time, to the same line.
    #[test]
    fn enter_goes_further_back_and_shift_m_returns_step_by_step() {
        let (mut app, dir, [first, second, third]) = app("steps");
        mark(&mut app, "+limit = 100;");
        press(&mut app, KeyCode::Enter);
        settle(&mut app);
        assert_eq!((at(&app), marked(&app)), (second.as_str(), "+limit = 100;"));
        assert_eq!(
            said(&app),
            format!("{} wrote this line in old.rs, renamed since. Enter: further back  M: back", short(&second))
        );
        assert!(app.diff_pane_focused());
        press(&mut app, KeyCode::Enter);
        settle(&mut app);
        assert_eq!((at(&app), marked(&app)), (first.as_str(), "+limit = 50;"));
        // Nothing before it: nothing moves.
        press(&mut app, KeyCode::Enter);
        settle(&mut app);
        assert_eq!(said(&app), format!("This line is new in {}: nothing before it. M: back", short(&first)));
        press(&mut app, KeyCode::Char('M'));
        settle(&mut app);
        assert_eq!((at(&app), marked(&app)), (second.as_str(), "+limit = 100;"));
        press(&mut app, KeyCode::Char('M'));
        settle(&mut app);
        assert_eq!((at(&app), marked(&app)), (third.as_str(), "+limit = 100;"));
        press(&mut app, KeyCode::Char('M'));
        assert!(said(&app).starts_with("Nothing to return to"));
        // A line that came with the rename, and one that only moved with it.
        mark(&mut app, "+seven");
        press(&mut app, KeyCode::Enter);
        settle(&mut app);
        assert_eq!(said(&app), format!("This line is new in {}: nothing before it.", short(&third)));
        mark(&mut app, "+four");
        press(&mut app, KeyCode::Enter);
        settle(&mut app);
        assert_eq!((at(&app), marked(&app)), (first.as_str(), "+four"));
        // In a changed file: a line without a partner, and a context line.
        select(&mut app, &second);
        mark(&mut app, "+zero");
        press(&mut app, KeyCode::Enter);
        assert!(app.line_origin_job.is_none());
        assert!(said(&app).starts_with("This line is new in"), "{}", said(&app));
        mark(&mut app, " three");
        press(&mut app, KeyCode::Enter);
        settle(&mut app);
        assert_eq!((at(&app), marked(&app)), (first.as_str(), "+three"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// `Shift+↓` marks the first line shown, the arrows move the mark over
    /// headers, `Esc` takes it off and only then leaves the pane.
    #[test]
    fn the_mark_moves_over_the_lines_of_the_files() {
        let (mut app, dir, _) = app("mark");
        app.commit_list_focus = CommitListFocus::Diff;
        press(&mut app, KeyCode::Down);
        assert_eq!((app.commit_diff_scroll, app.marked_line()), (1, None), "no mark: it scrolls");
        app.commit_diff_scroll = 0;
        screen(&mut app, 120, 40);
        app.process_key(KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT));
        assert_eq!(marked(&app), "+another file");
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(marked(&app), "+zero", "over the header of the next file");
        press(&mut app, KeyCode::Up);
        assert_eq!(marked(&app), "+another file");
        press(&mut app, KeyCode::Up);
        assert_eq!(marked(&app), "+another file", "the first one");
        let rows = screen(&mut app, 120, 40);
        assert!(rows.iter().any(|row| row.contains('\u{258c}') && row.contains("+another file")), "{rows:#?}");
        // A pane lower than the text scrolls with the mark.
        screen(&mut app, 120, 24);
        for _ in 0..60 {
            press(&mut app, KeyCode::Down);
            assert!(screen(&mut app, 120, 24).iter().any(|row| row.contains('\u{258c}')));
        }
        assert_eq!(marked(&app), "-same 19", "the last line of the diff");
        press(&mut app, KeyCode::Esc);
        assert!(app.marked_line().is_none() && app.diff_pane_focused());
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.commit_list_focus, CommitListFocus::List);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// `Esc` stops git; a result that comes after the user went on to
    /// another commit is only said; under a menu it waits.
    #[test]
    fn a_search_can_be_stopped_and_never_moves_a_cursor_that_went_on() {
        let (mut app, dir, [first, second, third]) = app("late");
        mark(&mut app, "-limit = 100;");
        press(&mut app, KeyCode::Enter);
        assert!(app.line_origin_job.is_some());
        let rows = screen(&mut app, 120, 40);
        assert!(rows.last().unwrap().contains("Looking for the origin of old.rs:3"), "{rows:#?}");
        press(&mut app, KeyCode::Esc);
        assert!(app.line_origin_job.is_none() && app.marked_line().is_some());

        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('.'));
        std::thread::sleep(std::time::Duration::from_millis(300));
        app.maybe_finish_line_origin();
        assert!(app.line_origin_job.is_some() && at(&app) == third, "the menu is open");
        press(&mut app, KeyCode::Esc);
        select(&mut app, &first);
        settle(&mut app);
        assert_eq!(at(&app), first);
        assert_eq!(said(&app), format!("old.rs:3 was written by {}.", short(&second)));
        assert!(app.jumps.is_empty());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// From the uncommitted changes and from staging: the old side is the
    /// last commit for what is staged, the index for what is not.
    #[test]
    fn uncommitted_lines_lead_into_the_history_too() {
        use crate::app::features::staging::StagingState;
        use crate::app::models::{ContextMenuAction, Mode};
        let (mut app, dir, [first, second, _]) = app("uncommitted");
        let text = file("staged\nzero\none\nlimit = 100;\nthree\nfour\nfive\nsix\n", "seven\n");
        std::fs::write(dir.join("new.rs"), &text).unwrap();
        run(&dir, &["add", "new.rs"]);
        std::fs::write(dir.join("new.rs"), text.replace("limit = 100;", "limit = 300;").replace("six", "6 six")).unwrap();
        app.set_working_tree(git::load_status(&dir).unwrap());
        app.list_state.select(Some(0));
        app.load_selected_stats();
        mark(&mut app, "-six");
        press(&mut app, KeyCode::Enter);
        settle(&mut app);
        assert_eq!((at(&app), marked(&app)), (first.as_str(), "+six"));
        press(&mut app, KeyCode::Char('M'));
        settle(&mut app);
        assert!(app.working_tree_selected());
        assert_eq!((marked(&app), said(&app)), ("-six", "Back to the uncommitted changes"));

        // Staging: the entry of the menu, on the line under the pointer.
        let mut staging = StagingState::new(&dir).unwrap();
        let row = staging.files.iter().position(|file| file.stage_state == git::StageState::Unstaged).unwrap();
        staging.select_by(&dir, row as isize - staging.list_state.selected().unwrap_or(0) as isize);
        let line = staging.diff_lines.iter().position(|line| line == "-limit = 100;").unwrap();
        app.staging = Some(staging);
        app.nav.push(Mode::Staging);
        app.focus_diff_pane();
        app.open_diff_menu(60, 5, line, None);
        let menu = app.context_menu.as_mut().unwrap();
        menu.selected = menu.actions.iter().position(|entry| *entry == ContextMenuAction::ShowLineOrigin).unwrap();
        app.execute_context_menu_action();
        settle(&mut app);
        assert!(matches!(app.mode(), Mode::Normal));
        assert_eq!((at(&app), marked(&app)), (second.as_str(), "+limit = 100;"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The names and the numbers of a diff, also with lines that look
    /// like a header.
    #[test]
    fn the_old_path_and_line_are_read_from_the_diff() {
        let lines: Vec<String> = [
            "diff --git a/old name.rs b/new name.rs", "similarity index 90%", "rename from old name.rs", "rename to new name.rs",
            "--- a/old name.rs\t", "+++ b/new name.rs\t", "@@ -4,3 +4,4 @@", " four", "--- a removed line", "+++ an added line", "+quite different",
            " six",
        ]
        .map(String::from)
        .to_vec();
        let before = |at: usize| line_before(&lines, at);
        let old = |line| Some(Asked { path: "old name.rs".into(), line, new_file: false });
        assert_eq!([before(7), before(8), before(10), before(11)], [old(4), old(5), None, old(6)]);
        assert_eq!(before(4), None, "a header");
        let added: Vec<String> = ["diff --git a/n.rs b/n.rs", "new file mode 100644", "--- /dev/null", "+++ b/n.rs", "@@ -0,0 +1,2 @@", "+one", "+two"]
            .map(String::from)
            .to_vec();
        assert_eq!(line_before(&added, 6), Some(Asked { path: "n.rs".into(), line: 2, new_file: true }));
        assert_eq!(file_line(&lines, 0, true), Some(7));
        assert_eq!(file_line(&lines, 7, false), None);
        let quoted: Vec<String> = ["diff --git \"a/\\305\\276.txt\" \"b/\\305\\276.txt\"", "--- \"a/\\305\\276.txt\"", "@@ -1 +1 @@", "-a"]
            .map(String::from)
            .to_vec();
        assert_eq!(line_before(&quoted, 3), None);
        assert!(name_in_quotes(&quoted, 3) && !name_in_quotes(&lines, 7));
    }
}

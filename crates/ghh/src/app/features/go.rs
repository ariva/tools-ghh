//! `:` quick go: a one-line bar on the lower border of the pane that has
//! the keys. In the commit list it takes the selection to a row number
//! or to the nearest commit the search finds (hash, `author X`,
//! `file X`, `msg X`, `code X`); in a diff pane to a line of the file.
//!
//! The search is the one of the popup (`features::search`): the bar
//! fills its inputs and runs it, so `n` / `N`, the highlight and the
//! `z` filter are those of any search.

use crate::app::App;
use crate::app::editor::history::{InputKind, Walk};
use crate::app::editor::line::{LineEdit, edit_line, insert_text};
use crate::app::features::search::SearchField;
use crate::app::models::Mode;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// Lines kept above the line gone to, as above a match of the find bar.
const ROWS_ABOVE: usize = 3;

/// The bar while it is typed into.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GoBar {
    pub text: String,
    pub cursor: usize,
    /// Why `Enter` went nowhere; gone with the next change of the text.
    pub notice: Option<String>,
    /// Opened with the keys in a diff pane: the text is a line number.
    pub in_diff: bool,
    /// `↑` / `↓` through what the bar of the list went to before.
    pub walk: Option<Walk>,
}

/// What the text of the bar asks for in the commit list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Go {
    /// Digits only: a row number, or a hash when no row has it.
    Number(usize),
    /// One input of the search and its text.
    Search(SearchField, String),
}

/// Reads the text of the bar. `author X` / `a X`, `file X` / `f X`,
/// `msg X` / `m X` and `code X` / `c X` name one input of the search; anything else is the
/// quick search, a keyword with nothing after it too. `None`: no text.
pub fn parse_go(text: &str) -> Option<Go> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    // Digits too many for a number can still be a hash.
    if text.bytes().all(|byte| byte.is_ascii_digit())
        && let Ok(number) = text.parse()
    {
        return Some(Go::Number(number));
    }
    let (word, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    let field = match word {
        "author" | "a" => SearchField::Author,
        "file" | "f" => SearchField::File,
        "msg" | "m" => SearchField::Message,
        "code" | "c" => SearchField::Code,
        _ => SearchField::Quick,
    };
    let rest = rest.trim();
    Some(match field == SearchField::Quick || rest.is_empty() {
        true => Go::Search(SearchField::Quick, text.to_string()),
        false => Go::Search(field, rest.to_string()),
    })
}

/// Where line `number` of a file is in `lines`, a diff: in the file
/// whose header is the nearest at or above `top`. The new side first,
/// then the old one (a removed line). A line the diff does not show
/// gives the last shown line before it, or the first numbered line of
/// the file. With the index comes the number found there. `None`: the
/// file has no numbered line.
pub fn diff_line_index(lines: &[String], top: usize, number: usize) -> Option<(usize, usize)> {
    let is_header = |line: &String| line.starts_with("diff --git ");
    let top = top.min(lines.len().checked_sub(1)?);
    let start = (0..=top)
        .rev()
        .find(|&index| is_header(&lines[index]))
        .unwrap_or(0);
    let end = (start + 1..lines.len())
        .find(|&index| is_header(&lines[index]))
        .unwrap_or(lines.len());
    let numbers = crate::ui::screens::diff::line_numbers(lines, start, end);
    let exact = |new_side: bool| {
        (numbers.iter())
            .position(|&(old, new)| if new_side { new } else { old } == Some(number))
            .map(|at| (start + at, number))
    };
    let before = || {
        (numbers.iter().enumerate())
            .filter_map(|(at, pair)| {
                pair.1
                    .filter(|&new| new < number)
                    .map(|new| (start + at, new))
            })
            .max_by_key(|&(_, new)| new)
    };
    let first = || {
        (numbers.iter().enumerate())
            .find_map(|(at, pair)| pair.1.or(pair.0).map(|found| (start + at, found)))
    };
    exact(true)
        .or_else(|| exact(false))
        .or_else(before)
        .or_else(first)
}

impl App {
    /// The bar is open and the pane it was opened in still has the keys.
    pub(crate) fn go_typing(&self) -> bool {
        match &self.diff_look.go {
            Some(bar) if bar.in_diff => self.diff_pane_focused(),
            Some(_) => matches!(self.mode(), Mode::Normal),
            None => false,
        }
    }

    /// `:`: open the bar, for the diff pane when it has the keys, else
    /// for the commit list. `false`: `:` is no key of this view.
    pub(crate) fn open_go(&mut self) -> bool {
        let in_diff = self.diff_pane_focused();
        if !in_diff && !matches!(self.mode(), Mode::Normal) {
            return false;
        }
        self.diff_look.go = Some(GoBar {
            in_diff,
            ..Default::default()
        });
        true
    }

    /// "Go to line" of a diff pane's menu: the keys go to the pane.
    pub(crate) fn open_go_to_line(&mut self) {
        self.focus_diff_pane();
        self.open_go();
    }

    /// A key while the bar is open. `true`: quit ghh (`Ctrl+C`).
    pub(crate) fn handle_go_input(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('c') if ctrl => return true,
            KeyCode::Char('v') if ctrl => self.paste_from_clipboard(),
            KeyCode::Esc => self.diff_look.go = None,
            KeyCode::Enter => self.run_go(),
            KeyCode::Up | KeyCode::Down => {
                let earlier = self.input_history.entries(InputKind::Go);
                // A line number of a diff is not worth keeping: no walk there.
                if let Some(bar) = self.diff_look.go.as_mut().filter(|bar| !bar.in_diff) {
                    let walk = bar
                        .walk
                        .get_or_insert_with(|| Walk::new(bar.text.clone(), earlier));
                    bar.text = match walk.step(key.code == KeyCode::Up) {
                        Some(text) => text.to_string(),
                        None => walk.draft.clone(),
                    };
                    bar.cursor = bar.text.chars().count();
                    bar.notice = None;
                }
            }
            _ => {
                if let Some(bar) = self.diff_look.go.as_mut()
                    && edit_line(&mut bar.text, &mut bar.cursor, key) == LineEdit::Changed
                {
                    bar.notice = None;
                    bar.walk = None;
                }
            }
        }
        false
    }

    /// Pasted text goes into the open bar, as one line.
    pub(crate) fn paste_go(&mut self, text: &str) {
        if let Some(bar) = self.diff_look.go.as_mut() {
            insert_text(&mut bar.text, &mut bar.cursor, text);
            bar.notice = None;
            bar.walk = None;
        }
    }

    /// `Enter`: go, and close the bar; when there is nowhere to go the
    /// bar stays and says why.
    fn run_go(&mut self) {
        let Some(bar) = self.diff_look.go.as_ref() else {
            return;
        };
        let text = bar.text.clone();
        // A search of the list is remembered for `↑`; a row number and a
        // line of a diff are not.
        let mut searched = false;
        let went = match (bar.in_diff, parse_go(&text)) {
            // Nothing typed: the bar of the list drops the search kept.
            (false, None) if self.search_kept() => {
                self.clear_search_results();
                Ok(())
            }
            (_, None) => Ok(()),
            (true, Some(Go::Number(number))) => self.go_to_diff_line(number),
            (true, Some(Go::Search(..))) => Err("a line number".to_string()),
            (false, Some(Go::Number(number))) if self.go_to_row(number) => Ok(()),
            (false, Some(Go::Number(_))) => {
                searched = true;
                self.go_to_match(SearchField::Quick, text.trim())
            }
            (false, Some(Go::Search(field, value))) => {
                searched = true;
                self.go_to_match(field, &value)
            }
        };
        match went {
            Ok(()) => {
                if searched {
                    self.input_history.add(InputKind::Go, &text);
                }
                self.diff_look.go = None;
            }
            Err(notice) => {
                if let Some(bar) = self.diff_look.go.as_mut() {
                    bar.notice = Some(notice);
                }
            }
        }
    }

    /// Select the row with the number drawn in front of it. `false`:
    /// the list has no such row.
    fn go_to_row(&mut self, number: usize) -> bool {
        // The working tree row is row 0 (`row_number`).
        let row = (number + usize::from(self.working_tree_row_shown())).checked_sub(1);
        let Some(row) = row.filter(|&row| row < self.visible.len()) else {
            return false;
        };
        self.list_state.select(Some(row));
        self.show_selected_commit();
        true
    }

    /// The selection moved to another commit: its diff from the top.
    fn show_selected_commit(&mut self) {
        self.commit_diff_scroll = 0;
        self.commit_diff_info_scroll = 0;
        self.schedule_selected_stats_load();
    }

    /// Run the search with `value` in `field` and nothing else, and
    /// stand on the match nearest to the selected commit. A search that
    /// finds nothing or fails leaves the search of before as it was;
    /// `Err` says what to show in the bar.
    fn go_to_match(&mut self, field: SearchField, value: &str) -> Result<(), String> {
        let near = self.selected_commit_index();
        let before = self.search.clone();
        self.search.values = Default::default();
        self.search.values[field.index()] = value.to_string();
        self.search.notice = None;
        // Set again by a search that ran: an error leaves it empty.
        self.search.executed_terms = None;
        self.execute_search_as(None);
        // git reads beside the UI: the list went to its first row for
        // it. Back to where `:` was typed; the matches come later.
        if let Some(job) = self.file_search_job.as_mut() {
            job.near = near;
            if let Some(near) = near {
                self.select_commit_idx(near);
            }
            return Ok(());
        }
        // A search that failed left the matches of before in place.
        let ran = self.search.executed_terms.is_some();
        if ran && let Some(commit_idx) = self.search.stand_near(near) {
            self.select_commit_idx(commit_idx);
            self.show_selected_commit();
            return Ok(());
        }
        let notice = self.search.notice.take().filter(|_| !ran);
        self.search = before;
        if self.search.filter_active {
            // The search that found nothing took the filter off.
            self.rebuild_visible();
        }
        if let Some(near) = near {
            self.select_commit_idx(near);
        }
        Err(notice.unwrap_or_else(|| "no match".to_string()))
    }

    /// Show line `number` of the file under the top of the diff pane.
    fn go_to_diff_line(&mut self, number: usize) -> Result<(), String> {
        // Numbers are those of the whole text, not of a folded one.
        self.unfold_diff();
        let top = self.diff_on_screen_scroll().map_or(0, |scroll| *scroll);
        let found = self
            .diff_on_screen_lines()
            .and_then(|lines| diff_line_index(lines, top, number));
        let Some((index, found)) = found else {
            return Err("no numbered lines here".to_string());
        };
        if let Some(scroll) = self.diff_on_screen_scroll() {
            *scroll = index.saturating_sub(ROWS_ABOVE);
        }
        // A selection is cells of the screen: the text under it moved.
        self.clear_text_selection();
        self.status_message = (found != number)
            .then(|| format!("Line {number} is not in this diff: line {found} shown."));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::features::commit_list::testing::{app_with, linear, merge_chain};
    use crate::app::features::staging::{StagingFocus, StagingState};
    use crate::app::models::CommitListFocus;

    fn press(app: &mut App, code: KeyCode) -> bool {
        app.process_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    /// `:`, the text, `Enter`.
    fn go(app: &mut App, text: &str) {
        press(app, KeyCode::Char(':'));
        for letter in text.chars() {
            press(app, KeyCode::Char(letter));
        }
        press(app, KeyCode::Enter);
    }

    fn notice(app: &App) -> Option<&str> {
        app.diff_look
            .go
            .as_ref()
            .and_then(|bar| bar.notice.as_deref())
    }

    #[test]
    fn the_text_is_a_number_a_keyword_with_its_text_or_a_quick_search() {
        let search = |field, text: &str| Some(Go::Search(field, text.to_string()));
        assert_eq!(parse_go("  "), None);
        assert_eq!(parse_go(" 42 "), Some(Go::Number(42)));
        assert_eq!(parse_go("abc123"), search(SearchField::Quick, "abc123"));
        assert_eq!(
            parse_go("author  Bob Lee "),
            search(SearchField::Author, "Bob Lee")
        );
        assert_eq!(parse_go("a bob"), search(SearchField::Author, "bob"));
        assert_eq!(
            parse_go("file src/main.rs"),
            search(SearchField::File, "src/main.rs")
        );
        assert_eq!(parse_go("f main.rs"), search(SearchField::File, "main.rs"));
        assert_eq!(
            parse_go("msg fix typo"),
            search(SearchField::Message, "fix typo")
        );
        assert_eq!(parse_go("m fix"), search(SearchField::Message, "fix"));
        assert_eq!(parse_go("code let x = 1"), search(SearchField::Code, "let x = 1"));
        assert_eq!(parse_go("c x"), search(SearchField::Code, "x"));
        // A keyword alone, or as the start of a word, is text.
        assert_eq!(parse_go("author"), search(SearchField::Quick, "author"));
        assert_eq!(
            parse_go("fix the file"),
            search(SearchField::Quick, "fix the file")
        );
        // More digits than a number holds: a hash.
        let long = "123456789012345678901234567890";
        assert_eq!(parse_go(long), search(SearchField::Quick, long));
    }

    /// A number is the row with that number; one no row has is looked
    /// for as a hash.
    #[test]
    fn a_number_selects_its_row_or_is_searched_as_a_hash() {
        let mut app = app_with(linear(30), "go-row");
        go(&mut app, "7");
        assert_eq!(app.selected_commit_index(), Some(6));
        assert!(app.diff_look.go.is_none() && app.search.matches.is_empty());
        // No row 222, and no hash with it either.
        go(&mut app, "222");
        assert_eq!(notice(&app), Some("no match"));
        assert_eq!(app.selected_commit_index(), Some(6));
        // Typing takes the notice away; `Esc` the bar.
        press(&mut app, KeyCode::Backspace);
        assert_eq!(notice(&app), None);
        press(&mut app, KeyCode::Esc);
        assert!(app.diff_look.go.is_none() && matches!(app.mode(), Mode::Normal));
        // No row 777, but a hash that starts with it.
        app.commits[20].hash = "777abc".into();
        go(&mut app, "777");
        assert_eq!(app.search.matches, [20]);
        assert_eq!(app.selected_commit_index(), Some(20));
        assert_eq!(app.search.value(SearchField::Quick), "777");
    }

    /// The match nearest to the selected commit is the one stood on,
    /// the lower one of two equally near; `n` / `N` go on from it.
    #[test]
    fn a_search_stands_on_the_nearest_match() {
        let mut app = app_with(linear(40), "go-nearest");
        app.list_state.select(Some(18));
        go(&mut app, "author Author 1");
        // "Author 1" is in Author 1 and Author 10 … Author 19.
        assert_eq!(
            app.search.matches,
            [1, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19]
        );
        assert_eq!(
            app.selected_commit_index(),
            Some(18),
            "the selected commit is a match"
        );
        assert_eq!(app.search.value(SearchField::Author), "Author 1");
        assert!(matches!(app.mode(), Mode::Normal) && app.diff_look.go.is_none());
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.selected_commit_index(), Some(19));
        press(&mut app, KeyCode::Char('N'));
        press(&mut app, KeyCode::Char('N'));
        assert_eq!(app.selected_commit_index(), Some(17));

        // Above and below: 22 is between subject-20 and subject-24.
        app.list_state.select(Some(22));
        go(&mut app, "msg subject-20 OR subject-24 OR subject-3");
        assert_eq!(
            app.search.matches,
            [3, 20, 24, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39]
        );
        assert_eq!(
            app.selected_commit_index(),
            Some(24),
            "equally near: the lower one"
        );
        assert_eq!(
            app.search.value(SearchField::Author),
            "",
            "one input, the others empty"
        );
        app.list_state.select(Some(5));
        go(&mut app, "hash3");
        assert_eq!(
            app.selected_commit_index(),
            Some(3),
            "the one above is nearer"
        );
    }

    /// A search that is kept goes with `Esc` in the list, and with
    /// `Enter` in an empty bar; `Esc` in the bar only closes the bar.
    #[test]
    fn esc_and_an_empty_bar_drop_the_search_kept() {
        let mut app = app_with(linear(20), "go-drop");
        go(&mut app, "m subject-1");
        press(&mut app, KeyCode::Char('z'));
        assert!(app.search.filter_active && app.visible.len() == 11);
        press(&mut app, KeyCode::Char(':'));
        press(&mut app, KeyCode::Esc);
        assert!(
            app.diff_look.go.is_none() && app.search.filter_active,
            "the bar, not the search"
        );
        press(&mut app, KeyCode::Esc);
        assert!(
            app.search.matches.is_empty() && !app.search.filter_active && app.visible.len() == 20
        );
        assert_eq!(app.status_message.as_deref(), Some("Search cleared."));

        go(&mut app, "a Author 1");
        assert_eq!(app.search.matches.len(), 11);
        go(&mut app, "");
        assert!(app.search.matches.is_empty() && app.diff_look.go.is_none());
        assert_eq!(app.status_message.as_deref(), Some("Search cleared."));
    }

    /// Inside a merge view `Esc` drops the search first; the next one
    /// leaves the view.
    #[test]
    fn esc_in_a_merge_view_drops_the_search_before_it_leaves_the_view() {
        let mut app = app_with(merge_chain(), "go-drop-in-view");
        app.select_commit_idx(1);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.drill_stack.len(), 1);
        go(&mut app, "subject-2");
        assert_eq!(app.search.matches, [2]);
        press(&mut app, KeyCode::Esc);
        assert!(app.search.matches.is_empty() && app.drill_stack.len() == 1);
        press(&mut app, KeyCode::Esc);
        assert!(app.drill_stack.is_empty());
    }

    /// `↑` / `↓` walk what the bar went to before; past the newest the
    /// text typed comes back, and typing ends the walk.
    #[test]
    fn up_and_down_walk_the_earlier_texts() {
        let mut app = app_with(linear(20), "go-walk");
        let text = |app: &App| app.diff_look.go.as_ref().unwrap().text.clone();
        press(&mut app, KeyCode::Char(':'));
        press(&mut app, KeyCode::Char('m'));
        let earlier = vec!["a Author 1".to_string(), "hash3".to_string()];
        app.diff_look.go.as_mut().unwrap().walk = Some(Walk::new("m".into(), earlier));
        press(&mut app, KeyCode::Up);
        assert_eq!(text(&app), "a Author 1");
        let bar = app.diff_look.go.as_ref().unwrap();
        assert_eq!(
            (bar.cursor, bar.walk.as_ref().unwrap().label().as_deref()),
            (10, Some("history 1 / 2"))
        );
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Up);
        assert_eq!(text(&app), "hash3", "stays on the oldest");
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        assert_eq!(text(&app), "m", "the text typed");
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Char('0'));
        assert!(text(&app) == "a Author 10" && app.diff_look.go.as_ref().unwrap().walk.is_none());
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.selected_commit_index(), Some(10));

        // No history: the keys change nothing. A diff pane has none.
        press(&mut app, KeyCode::Char(':'));
        press(&mut app, KeyCode::Up);
        assert_eq!(text(&app), "");
        let mut app = staging_app("walk");
        press(&mut app, KeyCode::Char(':'));
        press(&mut app, KeyCode::Up);
        assert!(app.diff_look.go.as_ref().unwrap().walk.is_none());
    }

    /// Nothing found: the bar says so and the search of before is as it
    /// was, with its filter.
    #[test]
    fn a_search_without_a_match_keeps_the_search_of_before() {
        let mut app = app_with(linear(20), "go-no-match");
        go(&mut app, "m subject-1");
        let found = app.search.matches.clone();
        assert_eq!(found.len(), 11);
        press(&mut app, KeyCode::Char('z'));
        assert!(app.search.filter_active && app.visible.len() == 11);
        let selected = app.selected_commit_index();

        go(&mut app, "author nobody");
        assert_eq!(notice(&app), Some("no match"));
        assert_eq!(app.search.matches, found);
        assert_eq!(app.search.value(SearchField::Message), "subject-1");
        assert_eq!(app.search.value(SearchField::Author), "");
        assert!(app.search.filter_active && app.visible.len() == 11);
        assert_eq!(app.selected_commit_index(), selected);
        // Under the filter a number is a row of what is shown.
        press(&mut app, KeyCode::Esc);
        go(&mut app, "3");
        assert_eq!(app.selected_commit_index(), Some(found[2]));

        // While the history loads the search says so in the bar.
        app.history_loading = true;
        go(&mut app, "hash1");
        assert!(
            notice(&app).unwrap().starts_with("History still loading"),
            "{:?}",
            notice(&app)
        );
    }

    /// Letters that are keys elsewhere are text in the bar, and `:` is
    /// text where text is typed. The bar belongs to the list, whichever
    /// pane of it has the keys.
    #[test]
    fn the_bar_takes_every_key_and_opens_only_where_it_acts() {
        let mut app = app_with(linear(5), "go-keys");
        app.commit_list_focus = CommitListFocus::Details;
        press(&mut app, KeyCode::Char(':'));
        assert!(app.go_typing() && !app.diff_look.go.as_ref().unwrap().in_diff);
        for letter in "qh?".chars() {
            assert!(!press(&mut app, KeyCode::Char(letter)));
        }
        assert!(!app.show_help && app.diff_look.go.as_ref().unwrap().text == "qh?");
        app.handle_paste("x\ny".to_string());
        assert_eq!(app.diff_look.go.as_ref().unwrap().text, "qh?xy");
        // Empty: `Enter` closes it, with nothing said.
        press(&mut app, KeyCode::Esc);
        go(&mut app, "");
        assert!(app.diff_look.go.is_none() && app.status_message.is_none());

        app.open_search();
        press(&mut app, KeyCode::Char(':'));
        assert!(app.diff_look.go.is_none() && app.search.value(SearchField::Quick) == ":");
    }

    /// Staging over two files; the second one has lines 10 – 14, line
    /// 11 removed and two added in its place, then lines 40 – 41.
    fn staging_app(name: &str) -> App {
        let dir = std::env::temp_dir().join(format!("ghh-go-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(dir.clone(), true);
        let _ = std::fs::remove_dir(&dir);
        app.nav.push(Mode::Staging);
        let mut staging = StagingState::from_files(&dir, Vec::new());
        let mut lines: Vec<String> =
            vec!["diff --git a/one b/one".into(), "@@ -1,30 +1,30 @@".into()];
        lines.extend((1..=30).map(|line| format!(" one {line}")));
        lines.extend(
            [
                "diff --git a/two b/two",
                "@@ -10,4 +10,5 @@",
                " ten",
                "-old eleven",
                "+new eleven",
                "+new twelve",
                " twelve",
                " thirteen",
                "@@ -40,2 +41,2 @@",
                " forty",
                " forty-one",
            ]
            .map(String::from),
        );
        staging.diff_lines = lines;
        staging.focus = StagingFocus::Diff;
        app.staging = Some(staging);
        (app.diff_look.columns, app.diff_look.lines_drawn) = (30, 10);
        app
    }

    #[test]
    fn a_line_is_looked_for_in_the_file_under_the_top_of_the_pane() {
        let app = staging_app("line-index");
        let lines = &app.staging.as_ref().unwrap().diff_lines;
        // The first file starts at 0: its line 12 is index 13.
        assert_eq!(diff_line_index(lines, 0, 12), Some((13, 12)));
        // The second file: header at 32, hunk header at 33.
        let two = 32;
        assert_eq!(diff_line_index(lines, two, 10), Some((two + 2, 10)));
        assert_eq!(
            diff_line_index(lines, two + 5, 11),
            Some((two + 4, 11)),
            "the new side first"
        );
        assert_eq!(diff_line_index(lines, two, 13), Some((two + 6, 13)));
        assert_eq!(
            diff_line_index(lines, two, 41),
            Some((two + 9, 41)),
            "the second hunk"
        );
        // Old line 40 is new line 41; 40 is no new line of the diff.
        assert_eq!(
            diff_line_index(lines, two, 40),
            Some((two + 9, 40)),
            "the old side"
        );
        assert_eq!(
            diff_line_index(lines, two, 30),
            Some((two + 7, 14)),
            "between the hunks"
        );
        assert_eq!(
            diff_line_index(lines, two, 3),
            Some((two + 2, 10)),
            "before the first"
        );
        assert_eq!(
            diff_line_index(lines, two, 900),
            Some((two + 10, 42)),
            "after the last"
        );
        assert_eq!(diff_line_index(&lines[..1], 0, 5), None, "a header alone");
        assert_eq!(diff_line_index(&[], 0, 5), None);
    }

    /// `:` in a diff pane takes a line number only; the pane goes to
    /// the line, a few lines above it kept in sight.
    #[test]
    fn a_number_in_a_diff_pane_shows_that_line() {
        let mut app = staging_app("line");
        let scroll = |app: &App| app.staging.as_ref().unwrap().diff_scroll;
        go(&mut app, "20");
        assert_eq!(scroll(&app), 21 - ROWS_ABOVE);
        assert!(app.diff_look.go.is_none() && app.status_message.is_none());

        app.staging.as_mut().unwrap().diff_scroll = 34;
        go(&mut app, "30");
        assert_eq!(scroll(&app), 39 - ROWS_ABOVE);
        assert_eq!(
            app.status_message.as_deref(),
            Some("Line 30 is not in this diff: line 14 shown.")
        );

        go(&mut app, "author bob");
        assert_eq!(notice(&app), Some("a line number"));
        assert!(app.search.matches.is_empty() && app.go_typing());
        press(&mut app, KeyCode::Esc);

        // The file list of staging has no bar.
        app.staging.as_mut().unwrap().focus = StagingFocus::FileList;
        press(&mut app, KeyCode::Char(':'));
        assert!(app.diff_look.go.is_none());
    }
}

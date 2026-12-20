//! `/` in the help popup: find an action or a key in the help of every
//! view, in the menu of the pane the help was opened from, and in the
//! questions of the FAQ.
//!
//! Nothing is written twice: the entries are read from the lines of
//! `features::help`, whose first 11 columns name the key. A line that
//! cannot be read that way fails a test.

use crate::app::App;
use crate::app::editor::line::{LineEdit, edit_line, insert_text};
use crate::app::features::help::{help_lines_of, help_title_of};
use crate::app::models::{ConfirmAction, Mode};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// Width of the key column of the results, as in the help itself.
const KEY_COLUMN: usize = 11;

/// Other words for what ghh calls differently: typed, then what the help
/// says. In small letters.
const SAME: [(&str, &[&str]); 14] = [
    ("amend", &["last commit"]),
    ("annotate", &["wrote it before", "wrote this line", "line comes from"]),
    ("blame", &["wrote it before", "wrote this line", "line comes from"]),
    ("checkout", &["switch to", "list, switch"]),
    ("download", &["pull", "fetch"]),
    ("find", &["search"]),
    ("fold", &["collapse"]),
    ("remove", &["delete", "discard", "take off", "drop"]),
    ("reorder", &["move the commit", "move commit"]),
    ("reword", &["edit selected commit", "edit commit"]),
    ("search", &["find"]),
    ("shortcut", &["key"]),
    ("terminal", &["shell"]),
    ("upload", &["push"]),
];

// ── Keys ────────────────

/// One key as both the help and the user may write it, in one spelling:
/// `Bksp` is `backspace`, `C-M-d` is `ctrl+alt+d`. A letter keeps its
/// case. `None`: no key.
fn key_name(written: &str) -> Option<String> {
    let mut rest = written;
    let (mut ctrl, mut alt, mut shift) = (false, false, false);
    loop {
        let long = |prefix: &str| {
            (rest.get(..prefix.len())).is_some_and(|start| start.eq_ignore_ascii_case(prefix)) && rest.len() > prefix.len()
        };
        let (flag, length) = if long("ctrl+") {
            (&mut ctrl, 5)
        } else if long("alt+") {
            (&mut alt, 4)
        } else if long("shift+") {
            (&mut shift, 6)
        } else if rest.len() > 2 && rest.starts_with("C-") {
            (&mut ctrl, 2)
        } else if rest.len() > 2 && rest.starts_with("M-") {
            (&mut alt, 2)
        } else if rest.len() > 2 && rest.starts_with("S-") {
            (&mut shift, 2)
        } else {
            break;
        };
        *flag = true;
        rest = &rest[length..];
    }
    let small = rest.to_lowercase();
    let mut base = match small.as_str() {
        "esc" | "escape" => "esc",
        "bksp" | "backspace" => "backspace",
        "space" => "space",
        "enter" | "return" => "enter",
        "tab" => "tab",
        "pgup" | "pageup" => "pgup",
        "pgdn" | "pagedown" => "pgdn",
        "home" => "home",
        "end" => "end",
        "del" | "delete" => "delete",
        "\u{2191}" | "up" => "up",
        "\u{2193}" | "down" => "down",
        "\u{2190}" | "left" => "left",
        "\u{2192}" | "right" => "right",
        // Two presses, in the message editor.
        "cc" | "dd" | "yy" => small.as_str(),
        _ if small.strip_prefix('f').is_some_and(|n| n.parse::<u8>().is_ok_and(|n| (1..=12).contains(&n))) => {
            small.as_str()
        }
        _ if rest.chars().count() == 1 && !rest.starts_with(char::is_whitespace) => rest,
        _ => return None,
    }
    .to_string();
    if base.chars().count() == 1 {
        // Shift and a letter is the capital; with Ctrl or Alt the case
        // says nothing.
        if ctrl || alt {
            base = base.to_lowercase();
        } else if shift && base.chars().all(char::is_alphabetic) {
            base = base.to_uppercase();
            shift = false;
        }
    }
    let modifiers = [(ctrl, "ctrl+"), (alt, "alt+"), (shift, "shift+")];
    Some(modifiers.iter().filter(|(on, _)| *on).map(|(_, name)| *name).collect::<String>() + &base)
}

/// The keys a key column names: `j/k, ↑/↓`, `[ / ]`, `C-M-d/u`, `1…6`.
/// A word that is no key gives none.
fn keys_of(column: &str) -> Vec<String> {
    let column = column.trim();
    if let Some(key) = key_name(column) {
        return vec![key];
    }
    let mut keys = Vec::new();
    for token in column.split_whitespace() {
        let token = match token.strip_suffix(',') {
            Some(rest) if !rest.is_empty() => rest,
            _ => token,
        };
        // Alone between two keys it only separates them.
        if token == "/" {
            continue;
        }
        if let Some(key) = key_name(token) {
            keys.push(key);
            continue;
        }
        let chars: Vec<char> = token.chars().collect();
        if let [from, '\u{2026}' | '-', to] = chars[..]
            && let (Some(from), Some(to)) = (from.to_digit(10), to.to_digit(10))
        {
            keys.extend((from..=to).map(|digit| digit.to_string()));
        } else if chars.iter().all(|c| "\u{2190}\u{2192}\u{2191}\u{2193}".contains(*c)) {
            keys.extend(chars.iter().filter_map(|c| key_name(&c.to_string())));
        } else {
            // `C-M-d/u`: the modifiers of the first are those of all.
            let mut parts = token.split('/');
            let first = parts.next().unwrap_or_default();
            let modifiers = &first[..first.rfind(['+', '-']).map_or(0, |at| at + 1)];
            let all: Option<Vec<String>> =
                std::iter::once(key_name(first)).chain(parts.map(|part| key_name(&format!("{modifiers}{part}")))).collect();
            keys.extend(all.unwrap_or_default());
        }
    }
    keys
}

/// The keys of the remarks "(also P / p)" of a text. A remark with a word
/// in it that is no key is none of them.
fn keys_in_remarks(text: &str) -> Vec<String> {
    text.split("(also ")
        .skip(1)
        .filter_map(|rest| rest.split_once(')').map(|(remark, _)| remark))
        .filter(|remark| remark.split_whitespace().all(|word| word == "/" || !keys_of(word).is_empty()))
        .flat_map(keys_of)
        .collect()
}

// ── Entries ────────────────

/// Where an entry comes from; the order of the groups of results.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Here,
    Elsewhere,
    Question,
}

impl Group {
    fn heading(self) -> &'static str {
        match self {
            Group::Here => "── In this view ──",
            Group::Elsewhere => "── Other views ──",
            Group::Question => "── FAQ ──",
        }
    }
}

/// Something that can be found: a key with what it does, an entry of the
/// menu, a question.
#[derive(Debug)]
struct Entry {
    group: Group,
    /// The view it is about, for those of other views.
    view: &'static str,
    section: String,
    /// The key column as written, or the number of the question.
    column: String,
    keys: Vec<String>,
    /// The whole text, as one line.
    text: String,
    /// Characters of the text that stand on the line of the key.
    first: usize,
    /// Entries of the menu that do the same.
    menu: Vec<String>,
    /// Where it stands: which of the pages, its first line, how many.
    /// `None`: only in the menu.
    place: Option<(usize, usize, usize)>,
}

/// A text the results lead to: the help of a view, or an answer.
struct Page {
    title: String,
    lines: Vec<String>,
}

impl Page {
    /// A question of the FAQ and its answer, no help of a view.
    fn is_answer(&self) -> bool {
        self.title.starts_with("Question")
    }
}

/// The entries of the help text `lines`: a key and what it does, with
/// the lines that go on under it.
fn read_entries(lines: &[String], group: Group, view: &'static str, page: usize) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    let mut section = String::new();
    for (at, line) in lines.iter().enumerate() {
        if line.starts_with('─') {
            section = line.trim_matches(|c| c == '─' || c == ' ').to_string();
        } else if line.starts_with(' ') {
            if let Some(entry) = entries.last_mut() {
                if entry.text.is_empty() {
                    entry.first = line.trim().chars().count();
                } else {
                    entry.text.push(' ');
                }
                entry.text.push_str(line.trim());
                if let Some((_, _, count)) = &mut entry.place {
                    *count += 1;
                }
            }
        } else {
            // The column ends at two blanks; a key that fills it has one.
            let chars: Vec<char> = line.chars().collect();
            let wide = line.find("  ").map(|byte| line[..byte].chars().count());
            let end = match wide {
                Some(end) if end < KEY_COLUMN => end,
                _ if chars.get(KEY_COLUMN - 1) == Some(&' ') => KEY_COLUMN - 1,
                Some(end) => end,
                None => chars.len(),
            };
            let column: String = chars[..end].iter().collect();
            let text = chars[end..].iter().collect::<String>().trim().to_string();
            entries.push(Entry {
                group,
                view,
                section: section.clone(),
                keys: keys_of(&column),
                column: column.trim().to_string(),
                first: text.chars().count(),
                text,
                menu: Vec::new(),
                place: Some((page, at, 1)),
            });
        }
    }
    for entry in &mut entries {
        let more = keys_in_remarks(&entry.text);
        entry.keys.extend(more);
    }
    entries
}

/// Keys that mean the same in every view, where the help says it for two
/// keys at once ("top / bottom") or for one pane only.
const SHARED: [(&str, &str); 42] = [
    ("j", "down"), ("down", "down"), ("k", "up"), ("up", "up"),
    ("p", "page down"), ("pgdn", "page down"), ("P", "page up"), ("pgup", "page up"),
    ("g", "to the top"), ("home", "to the top"), ("G", "to the end"), ("end", "to the end"),
    ("/", "find"), (":", "go to"), (".", "menu"), ("tab", "another pane"), ("esc", "back"), ("backspace", "back"),
    ("n", "next match"), ("N", "previous match"),
    ("b", "branches"), ("t", "tags"), ("s", "staging"), ("S", "stashes"), ("u", "undo list"), ("o", "options"),
    ("i", "repositories"), ("left", "previous view"), ("right", "next view"),
    ("<", "earlier key hints"), (">", "more key hints"),
    ("~", "wrap long lines"), ("#", "line numbers"),
    ("(", "diff to the left"), (")", "diff to the right"),
    ("shift+left", "diff to the left"), ("shift+right", "diff to the right"),
    ("[", "first parent"), ("]", "nearest child"), ("{", "previous label"), ("}", "next label"),
    ("|", "mark to compare"),
];

/// What the key `pressed` (as `format_key_event` names it) does in `mode`,
/// in few words, for the debug log: those of the help where it has an
/// entry for this key alone, cut after the first thing said. `None`: not
/// known, or it depends on the row or pane.
pub(crate) fn what_key_does(mode: &Mode, with_diff: bool, pressed: &str) -> Option<String> {
    let key = key_name(pressed)?;
    let entries = read_entries(&help_lines_of(mode, with_diff), Group::Here, "", 0);
    let mut of_key = entries.iter().filter(|entry| entry.keys.contains(&key)).peekable();
    let views = !matches!(mode, Mode::Confirm(..) | Mode::Edit | Mode::Squash | Mode::Move | Mode::Debugger);
    // `n` is No in a question.
    // The arrows stay inside these two.
    let sides = matches!(mode, Mode::Compare | Mode::Conflict) && ["left", "right"].contains(&key.as_str());
    let shared = (SHARED.iter())
        .find(|(name, _)| *name == key && !sides && (views || !"nNbtsSuoi".contains(name)))
        .map(|(_, does)| does.to_string());
    if views && key.len() == 1 && key.starts_with(|c: char| c.is_ascii_digit()) && of_key.peek().is_some_and(|entry| entry.keys.len() > 1) {
        return Some(format!("view {key}"));
    }
    // A key the help does not name does nothing, whatever it does elsewhere.
    let first = of_key.peek()?;
    let alone = first.keys.len() == 1 && !key.chars().all(|c| "/:.~#".contains(c)) && key != "esc" && key != "tab";
    if !alone && shared.is_some() {
        return shared;
    }
    let line: String = first.text.chars().take(first.first).collect();
    if ["in the ", "on a ", "with the "].iter().any(|start| line.starts_with(start)) {
        return shared;
    }
    let end = [" (", "; ", ": ", ". "].iter().filter_map(|stop| line.find(stop)).min().unwrap_or(line.len());
    Some(line[..end].trim_end_matches(['.', ',', ';', ':']).to_string())
}

/// A label of a menu as its text and its key: `Delete commit…  D`.
fn split_label(label: &str) -> (&str, Vec<String>) {
    match label.rsplit_once("  ") {
        Some((text, key)) if !keys_of(key).is_empty() => (text, keys_of(key)),
        _ => (label, Vec::new()),
    }
}

/// Put the entries of a menu to the keys that do the same: the key is the
/// same, and of two entries of one key the one with more words of the
/// label. The others are entries of their own.
fn join_menu(entries: &mut Vec<Entry>, labels: &[&'static str]) {
    let mut alone = Vec::new();
    for label in labels {
        let (text, keys) = split_label(label);
        let words: Vec<String> = words_in(text);
        let shared = |entry: &Entry| {
            let said = words_in(&entry.text);
            words.iter().filter(|word| said.contains(word)).count()
        };
        let same: Vec<usize> = (entries.iter().enumerate())
            .filter(|(_, entry)| entry.group == Group::Here && keys.iter().any(|key| entry.keys.contains(key)))
            .map(|(at, _)| at)
            .collect();
        let best = match same[..] {
            [] => None,
            [only] => Some(only),
            // The first of equals.
            _ => same.iter().rev().copied().max_by_key(|at| shared(&entries[*at])).filter(|at| shared(&entries[*at]) > 0),
        };
        match best {
            Some(at) => entries[at].menu.push(text.to_string()),
            None => alone.push(Entry {
                group: Group::Here,
                view: "",
                section: String::new(),
                column: if keys.is_empty() { "menu (.)".into() } else { label[text.len()..].trim().to_string() },
                keys,
                first: text.chars().count(),
                text: text.to_string(),
                menu: Vec::new(),
                place: None,
            }),
        }
    }
    // Under the entries of this view.
    let at = entries.iter().position(|entry| entry.group != Group::Here).unwrap_or(entries.len());
    entries.splice(at..at, alone);
}

/// The words of a text of four letters and more, in small letters:
/// shorter ones ("the", "of") say nothing about what is meant.
fn words_in(text: &str) -> Vec<String> {
    (text.split(|c: char| !c.is_alphanumeric()))
        .filter(|word| word.chars().count() >= 4)
        .map(str::to_lowercase)
        .collect()
}

// ── Matching ────────────────

/// What was typed, taken apart.
#[derive(Debug, Default, PartialEq)]
struct Query {
    /// `key:D`: only entries of these keys. One that is no key is in here
    /// as typed and finds nothing.
    keys: Vec<String>,
    /// In small letters, and as typed for a single character.
    words: Vec<String>,
}

impl Query {
    fn read(text: &str) -> Self {
        let mut query = Self::default();
        // A blank after the colon is easily typed.
        for word in text.replace("key: ", "key:").split_whitespace() {
            match word.strip_prefix("key:") {
                Some("") => {}
                Some(key) => query.keys.push(key_name(key).unwrap_or_else(|| key.to_string())),
                None if word.chars().count() == 1 => query.words.push(word.to_string()),
                None => query.words.push(word.to_lowercase()),
            }
        }
        query
    }

    fn is_empty(&self) -> bool {
        self.keys.is_empty() && self.words.is_empty()
    }

    /// How well an entry fits, 0 the best; `None`: not at all.
    fn rank(&self, entry: &Entry) -> Option<u8> {
        if !self.keys.iter().all(|key| entry.keys.contains(key)) {
            return None;
        }
        // One word that is a key ("D", "space"): its entries come first.
        // Not "delete", which is what a key does far more often.
        if let [word] = &self.words[..]
            && word != "delete"
            && key_name(word).is_some_and(|key| entry.keys.contains(&key))
        {
            return Some(0);
        }
        let first: String = entry.text.chars().take(entry.first).collect::<String>().to_lowercase();
        let text = entry.text.to_lowercase();
        let menu = entry.menu.join(" ").to_lowercase();
        let around = format!("{} {} {}", entry.view, entry.section, entry.column).to_lowercase();
        // What an entry starts with is what it is about.
        let starts = |text: &str| self.words.iter().any(|word| text.starts_with(word.as_str()));
        let about = starts(&first) || entry.menu.iter().any(|label| starts(&label.to_lowercase()));
        let best = if self.words.is_empty() || about { 1 } else { 2 };
        let (mut worst, mut in_text) = (best, self.words.is_empty());
        for word in &self.words {
            let mut chars = word.chars();
            let rank = if let (Some(_), None) = (chars.next(), chars.next()) {
                // A letter is in every text: a key, or a word of its own.
                let alone = self.words.len() > 1 && text.split_whitespace().any(|said| said == word);
                if !entry.keys.contains(word) && !alone {
                    return None;
                }
                best
            } else if first.contains(word) || menu.contains(word) {
                best
            } else if text.contains(word) {
                3
            } else if SAME.iter().any(|(typed, said)| {
                typed == word && said.iter().any(|said| text.contains(said) || menu.contains(said))
            }) {
                4
            } else if around.contains(word) {
                // Alone it would bring the whole view or section.
                worst = worst.max(5);
                continue;
            } else {
                return None;
            };
            in_text = true;
            worst = worst.max(rank);
        }
        in_text.then_some(worst)
    }
}

// ── The search ────────────────

/// The open search of the help popup.
pub struct HelpSearch {
    pub text: String,
    pub cursor: usize,
    /// Letters go into the text; else they are keys again.
    pub typing: bool,
    entries: Vec<Entry>,
    pages: Vec<Page>,
    /// Indexes into `entries`, in the order shown.
    found: Vec<usize>,
    /// Index into `found`.
    selected: usize,
    /// First row of the results shown.
    scroll: usize,
    /// Enter on a result: the page it stands on, and its lines there.
    open: Option<(usize, std::ops::Range<usize>)>,
}

/// A row of the results, as wide as the popup lets it be.
#[derive(Debug, PartialEq)]
pub struct ResultRow {
    pub text: String,
    /// Which result it belongs to; `None`: the name of a group.
    pub result: Option<usize>,
    pub selected: bool,
    /// Characters to mark as found, as ranges.
    pub marks: Vec<(usize, usize)>,
}

impl HelpSearch {
    /// The search over the help of `here`, of the other views, the menu
    /// with these labels, and the questions.
    fn new(here: &Mode, menu: &[&'static str]) -> Self {
        let modes = [
            Mode::Normal,
            Mode::Refs,
            Mode::Staging,
            Mode::Stash,
            Mode::Reflog,
            Mode::Repos,
            Mode::UndoList,
            Mode::Options,
            Mode::Compare,
            Mode::Conflict,
            Mode::Squash,
            Mode::Move,
            Mode::Search,
            Mode::Edit,
            Mode::EditCommitMessage,
            Mode::Confirm(ConfirmAction::Quit, true),
        ];
        let own_title = help_title_of(here);
        let mut pages = Vec::new();
        let mut entries: Vec<Entry> = Vec::new();
        let others = modes.iter().filter(|mode| help_title_of(mode) != own_title);
        for mode in std::iter::once(here).chain(others) {
            let title = help_title_of(mode);
            // With the keys of the diff pane, also while it is hidden.
            let lines = help_lines_of(mode, true);
            let group = if pages.is_empty() { Group::Here } else { Group::Elsewhere };
            let view = title.strip_suffix(" Help").unwrap_or(title);
            for entry in read_entries(&lines, group, view, pages.len()) {
                // The keys every view shares are said once.
                if group == Group::Here
                    || !entries.iter().any(|known| known.column == entry.column && known.text == entry.text)
                {
                    entries.push(entry);
                }
            }
            pages.push(Page { title: title.to_string(), lines });
        }
        join_menu(&mut entries, menu);
        for row in crate::faq::questions() {
            let text = row.question.replace('`', "");
            entries.push(Entry {
                group: Group::Question,
                view: "",
                section: String::new(),
                column: row.number.clone(),
                // Not found by a key: an answer names many.
                keys: Vec::new(),
                first: text.chars().count(),
                text,
                menu: Vec::new(),
                place: Some((pages.len(), 0, 0)),
            });
            let answer = row.answer.replace('`', "");
            pages.push(Page { title: format!("Question {}", row.number), lines: vec![row.question.replace('`', ""), answer] });
        }
        Self {
            text: String::new(),
            cursor: 0,
            typing: true,
            entries,
            pages,
            found: Vec::new(),
            selected: 0,
            scroll: 0,
            open: None,
        }
    }

    /// The text changed: the results are those of the new one.
    fn search(&mut self) {
        let query = Query::read(&self.text);
        self.selected = 0;
        self.scroll = 0;
        self.open = None;
        let mut ranked: Vec<(Group, u8, usize)> = Vec::new();
        if !query.is_empty() {
            for (at, entry) in self.entries.iter().enumerate() {
                let mut rank = query.rank(entry);
                // An answer is searched too, after the questions.
                if rank.is_none()
                    && let (Group::Question, Some((page, ..))) = (entry.group, entry.place)
                    && query.keys.is_empty()
                    && query.words.iter().all(|word| word.chars().count() > 1)
                {
                    let all = self.pages[page].lines.join(" ").to_lowercase();
                    rank = query.words.iter().all(|word| all.contains(word)).then_some(6);
                }
                ranked.extend(rank.map(|rank| (entry.group, rank, at)));
            }
        }
        ranked.sort();
        self.found = ranked.into_iter().map(|(.., at)| at).collect();
    }

    /// There is something to search for: the results are on screen, not
    /// the help.
    fn has_query(&self) -> bool {
        !Query::read(&self.text).is_empty()
    }

    /// How many were found; `None` while nothing is searched for.
    pub fn count(&self) -> Option<usize> {
        self.has_query().then_some(self.found.len())
    }

    /// The results as rows `width` characters wide.
    pub fn rows(&self, width: usize) -> Vec<ResultRow> {
        let query = Query::read(&self.text);
        let room = width.saturating_sub(KEY_COLUMN + 2).max(10);
        let mut rows: Vec<ResultRow> = Vec::new();
        let mut group = None;
        for (result, &at) in self.found.iter().enumerate() {
            let entry = &self.entries[at];
            if group != Some(entry.group) {
                group = Some(entry.group);
                rows.push(ResultRow {
                    text: format!("  {}", entry.group.heading()),
                    result: None,
                    selected: false,
                    marks: Vec::new(),
                });
            }
            let selected = result == self.selected;
            let view = if entry.group == Group::Elsewhere { format!("{}: ", entry.view) } else { String::new() };
            let mut lines = if selected {
                crate::faq::wrap(&format!("{view}{}", entry.text), room)
            } else {
                // One line: the view, and of the text the part with the
                // word that was found.
                let room = room.saturating_sub(view.chars().count());
                let marks = query.marks(&entry.text);
                vec![view + &crate::ui::helpers::truncate_keeping_match(&entry.text, room, &marks)]
            };
            if selected {
                for label in &entry.menu {
                    lines.extend(crate::faq::wrap(&format!("menu (.): {label}"), room));
                }
                match (entry.place, entry.keys.is_empty()) {
                    (None, true) => lines.push("no key: only in the menu".into()),
                    (None, false) => lines.push("menu (.)".into()),
                    (Some(_), _) => {}
                }
            }
            for (number, line) in lines.into_iter().enumerate() {
                let marker = if selected && number == 0 { "> " } else { "  " };
                let column = if number == 0 { entry.column.as_str() } else { "" };
                // A key longer than its column pushes the text.
                let text = format!("{marker}{column:<w$} {line}", w = KEY_COLUMN - 1);
                let offset = text.chars().count() - line.chars().count();
                let marks = query.marks(&line).into_iter().map(|(from, to)| (from + offset, to + offset)).collect();
                rows.push(ResultRow { text, result: Some(result), selected, marks });
            }
        }
        rows
    }

    /// First row to draw of `rows`, with room for `height` of them.
    pub fn first_row(&self, rows: usize, height: usize) -> usize {
        self.scroll.min(rows.saturating_sub(height))
    }

    /// Scroll so that the selected result is in sight, whole when it fits.
    fn keep_in_sight(&mut self, width: usize, height: usize) {
        let rows = self.rows(width);
        let Some(first) = rows.iter().position(|row| row.selected) else {
            return;
        };
        let last = rows.iter().rposition(|row| row.selected).unwrap_or(first);
        // With the name of its group when it is the first of it.
        let first = if first > 0 && rows[first - 1].result.is_none() { first - 1 } else { first };
        self.scroll = self.scroll.max((last + 1).saturating_sub(height)).min(first);
    }
}

impl Query {
    /// Where the words stand in `text`, as ranges of characters in order.
    fn marks(&self, text: &str) -> Vec<(usize, usize)> {
        let small: Vec<char> = text.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect();
        let mut marks: Vec<(usize, usize)> = Vec::new();
        for word in self.words.iter().filter(|word| word.chars().count() > 1) {
            let word: Vec<char> = word.chars().collect();
            marks.extend((0..small.len()).filter(|at| small[*at..].starts_with(&word)).map(|at| (at, at + word.len())));
        }
        marks.sort();
        // Two words can stand over each other.
        let mut last = 0;
        marks.retain(|(from, to)| {
            let apart = *from >= last;
            if apart {
                last = *to;
            }
            apart
        });
        marks
    }
}

// ── App impl ────────────────

impl App {
    /// Letters go into the search of the help.
    pub(crate) fn help_typing(&self) -> bool {
        self.show_help && self.help_search.as_ref().is_some_and(|search| search.typing)
    }

    /// The results are what the popup shows, not a help text.
    pub(crate) fn help_results(&self) -> Option<&HelpSearch> {
        self.help_search.as_ref().filter(|search| search.open.is_none() && search.has_query())
    }

    /// The page a result was opened on: title and lines, as wide as the
    /// popup, and the lines of the result: of an answer, the question.
    pub(crate) fn help_page(&self) -> Option<(&str, Vec<String>, std::ops::Range<usize>)> {
        let search = self.help_search.as_ref()?;
        let (page, lines) = search.open.as_ref()?;
        let page = &search.pages[*page];
        if !page.is_answer() {
            return Some((&page.title, page.lines.clone(), lines.clone()));
        }
        // Only an answer is longer than a row. The question over it has a
        // blank row to itself.
        let mut parts = page.lines.iter().map(|line| crate::faq::wrap(line, self.help_text_size().0));
        let mut text = parts.next().unwrap_or_default();
        let question = 0..text.len();
        text.push(String::new());
        text.extend(parts.flatten());
        Some((&page.title, text, question))
    }

    /// The page that is open is a question of the FAQ.
    pub(crate) fn help_page_is_answer(&self) -> bool {
        let search = self.help_search.as_ref();
        search.is_some_and(|search| search.open.as_ref().is_some_and(|(page, _)| search.pages[*page].is_answer()))
    }

    /// Characters in a row of the help popup, and how many rows it has.
    fn help_text_size(&self) -> (usize, usize) {
        let popup = self.help_popup_rect().unwrap_or_default();
        let pane = crate::app::layout::help_text_pane(popup);
        (usize::from(pane.width.saturating_sub(4)), usize::from(pane.height.saturating_sub(2)))
    }

    /// `/`: open the search, or type in the one that is open.
    fn open_help_search(&mut self) {
        if let Some(search) = self.help_search.as_mut() {
            search.typing = true;
            search.open = None;
            return;
        }
        let menu: Vec<&'static str> = self.menu_behind_help();
        self.help_search = Some(HelpSearch::new(self.mode(), &menu));
        self.help_scroll = 0;
    }

    /// The menu `.` would open on the pane behind the help: the key is
    /// pressed, and the menu taken away before anyone sees it.
    fn menu_behind_help(&mut self) -> Vec<&'static str> {
        if self.current_view().is_none() || self.context_menu.is_some() {
            return Vec::new();
        }
        let said = self.status_message.clone();
        self.show_help = false;
        self.handle_key(KeyEvent::new(KeyCode::Char('.'), KeyModifiers::NONE));
        self.show_help = true;
        self.status_message = said;
        let menu = self.context_menu.take().map(|menu| menu.actions).unwrap_or_default();
        menu.into_iter().filter(|action| !action.is_dynamic()).map(|action| action.label(true)).collect()
    }

    /// Pasted text goes into the search, as one line.
    pub(crate) fn paste_help_search(&mut self, text: &str) {
        if let Some(search) = self.help_search.as_mut() {
            insert_text(&mut search.text, &mut search.cursor, text);
            search.search();
        }
    }

    /// Move to another result; `delta` counts results.
    fn select_help_result(&mut self, delta: isize) {
        let (width, height) = self.help_text_size();
        if let Some(search) = self.help_search.as_mut() {
            search.selected =
                search.selected.saturating_add_signed(delta).min(search.found.len().saturating_sub(1));
            search.keep_in_sight(width, height);
        }
    }

    /// The wheel over the results: they scroll, the selected one stays.
    pub(crate) fn scroll_help_results(&mut self, down: bool) {
        let (width, height) = self.help_text_size();
        if let Some(search) = self.help_search.as_mut() {
            let rows = search.rows(width).len();
            let at = search.first_row(rows, height);
            search.scroll = if down { at + 3 } else { at.saturating_sub(3) }.min(rows.saturating_sub(height));
        }
    }

    /// Enter on a result: the help it stands in, at its place, or the
    /// answer. An entry that is only in the menu has no place.
    pub(crate) fn open_help_result(&mut self) {
        let Some(search) = self.help_search.as_mut() else {
            return;
        };
        let place = search.found.get(search.selected).and_then(|at| search.entries[*at].place);
        let Some((page, line, count)) = place else {
            return;
        };
        search.open = Some((page, line..line + count));
        // The line above it too: the section, or what comes before.
        self.help_scroll = line.saturating_sub(1);
        self.scroll_help(0, 0);
    }

    /// A click on row `row` of the text of the popup. False: there is no
    /// result.
    pub(crate) fn click_help_result(&mut self, row: usize) -> bool {
        let (width, height) = self.help_text_size();
        let Some(search) = self.help_search.as_mut() else {
            return false;
        };
        let rows = search.rows(width);
        let at = search.first_row(rows.len(), height) + row;
        let Some(result) = rows.get(at).and_then(|row| row.result) else {
            return false;
        };
        search.typing = false;
        // The rows stay where they are: the second click of a double
        // click is on the same one.
        search.scroll = at - row;
        search.selected = result;
        true
    }

    /// Keys of the search of the help; false: not one of them, the help
    /// has it.
    pub(crate) fn handle_help_search(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let Some(search) = self.help_search.as_mut() else {
            if key.code == KeyCode::Char('/') {
                self.open_help_search();
                return true;
            }
            return false;
        };
        if search.typing {
            match key.code {
                KeyCode::Char('v') if ctrl => self.paste_from_clipboard(),
                KeyCode::Esc => self.help_search = None,
                KeyCode::Enter if !search.has_query() => self.help_search = None,
                KeyCode::Enter => search.typing = false,
                KeyCode::Down | KeyCode::Up => {
                    search.typing = false;
                    self.select_help_result(if key.code == KeyCode::Down { 1 } else { -1 });
                }
                _ => {
                    if edit_line(&mut search.text, &mut search.cursor, key) == LineEdit::Changed {
                        search.search();
                    }
                }
            }
            return true;
        }
        if key.code == KeyCode::Char('/') {
            self.open_help_search();
            return true;
        }
        if search.open.is_some() {
            // Back to the results; every other key is one of the help.
            if matches!(key.code, KeyCode::Esc | KeyCode::Backspace) {
                search.open = None;
                return true;
            }
            return false;
        }
        let page = self.help_text_size().1.saturating_sub(1).max(1) as isize;
        match key.code {
            KeyCode::Esc | KeyCode::Backspace => self.help_search = None,
            KeyCode::Enter => self.open_help_result(),
            KeyCode::Down | KeyCode::Char('j') => self.select_help_result(1),
            KeyCode::Up | KeyCode::Char('k') => self.select_help_result(-1),
            KeyCode::PageDown | KeyCode::Char('p') => self.select_help_result(page),
            KeyCode::PageUp | KeyCode::Char('P') => self.select_help_result(-page),
            KeyCode::Home | KeyCode::Char('g') => self.select_help_result(isize::MIN),
            KeyCode::End | KeyCode::Char('G') => self.select_help_result(isize::MAX),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::features::commit_list::testing::{app_with, linear, press, screen, set_screen};

    /// Key columns that name no key, on purpose. A new one has to be put
    /// here, or be written as the others are.
    const NO_KEYS: [&str; 41] = [
        "mouse", "Mouse", "session", "questions", "diffs", "[U]", "[R]", "locked", "missing", "markers", "Upstream",
        "Merged", "In main", "Remote", "bottom", "Conflict", "ours", "theirs", "result", "outside", "typing", "Dates", "File name", "File opts", "Code",
        "Scope", "Quick", "Hash", "Message", "Author", "Date", "File", "Branch", "Tag", "exit",
        "$GHH_HASH $GHH_BRANCH $GHH_FILE $GHH_PATH", "Message field is read-only preview", "Reference", "Tree", "panes",
        "Subject",
    ];

    fn modes() -> Vec<Mode> {
        vec![
            Mode::Normal,
            Mode::Refs,
            Mode::Staging,
            Mode::Stash,
            Mode::Reflog,
            Mode::Repos,
            Mode::UndoList,
            Mode::Options,
            Mode::Compare,
            Mode::Conflict,
            Mode::Squash,
            Mode::Move,
            Mode::Search,
            Mode::Edit,
            Mode::EditCommitMessage,
            Mode::Debugger,
            Mode::Confirm(ConfirmAction::Quit, true),
        ]
    }

    /// Every line of every help is read: each belongs to an entry, and
    /// each key column gives its keys or is known to name none.
    #[test]
    fn every_line_of_every_help_is_read() {
        for mode in modes() {
            let lines = help_lines_of(&mode, true);
            let entries = read_entries(&lines, Group::Here, "", 0);
            let read: usize = entries.iter().filter_map(|entry| entry.place).map(|(.., count)| count).sum();
            let sections = lines.iter().filter(|line| line.starts_with('─')).count();
            assert_eq!(read + sections, lines.len(), "{mode:?}");
            for entry in entries {
                assert!(
                    !entry.keys.is_empty() || NO_KEYS.contains(&entry.column.as_str()),
                    "{mode:?}: no key in {:?} ({})",
                    entry.column,
                    entry.text
                );
                assert!(!entry.text.is_empty() || NO_KEYS.contains(&entry.column.as_str()), "{mode:?}: {entry:?}");
            }
        }
    }

    #[test]
    fn key_columns_are_read_as_keys() {
        for (column, keys) in [
            ("j/k, \u{2191}/\u{2193}", &["j", "k", "up", "down"][..]),
            ("[ / ]", &["[", "]"]),
            ("/", &["/"]),
            ("-", &["-"]),
            ("+ / -", &["+", "-"]),
            ("C-M-d/u", &["ctrl+alt+d", "ctrl+alt+u"]),
            ("\\, S-Enter", &["\\", "shift+enter"]),
            ("1\u{2026}6 \u{2190}\u{2192}", &["1", "2", "3", "4", "5", "6", "left", "right"]),
            ("Shift+\u{2190}/\u{2192}", &["shift+left", "shift+right"]),
            ("Shift+PgUp/PgDn, wheel", &["shift+pgup", "shift+pgdn"]),
            ("Esc, Bksp", &["esc", "backspace"]),
            ("r, F5", &["r", "f5"]),
            ("~ # ( )", &["~", "#", "(", ")"]),
            (".  menu", &["."]),
            ("mouse", &[]),
        ] {
            assert_eq!(keys_of(column), keys, "{column:?}");
        }
        assert_eq!(key_name("shift+d").as_deref(), Some("D"));
        assert_eq!(key_name("CTRL+F").as_deref(), Some("ctrl+f"));
        assert_eq!(key_name("ctrl+/").as_deref(), Some("ctrl+/"));
        assert_eq!(keys_in_remarks("jump by page (also P / p)"), ["P", "p"]);
        assert!(keys_in_remarks("staging (also Enter on row 0)").is_empty());
    }

    /// The commit list with its help and the search open.
    fn searching(name: &str, text: &str) -> App {
        let mut app = app_with(linear(4), name);
        app.list_state.select(Some(0));
        set_screen(120, 40);
        press(&mut app, KeyCode::Char('h'));
        press(&mut app, KeyCode::Char('/'));
        type_in(&mut app, text);
        app
    }

    fn type_in(app: &mut App, text: &str) {
        text.chars().for_each(|c| {
            press(app, KeyCode::Char(c));
        });
    }

    /// Key column and first line of what was found in this view.
    fn here(app: &App) -> Vec<(&str, &str)> {
        let search = app.help_search.as_ref().unwrap();
        (search.found.iter().map(|at| &search.entries[*at]))
            .filter(|entry| entry.group == Group::Here)
            .map(|entry| (entry.column.as_str(), entry.text.as_str()))
            .collect()
    }

    fn first(app: &App) -> &Entry {
        let search = app.help_search.as_ref().unwrap();
        &search.entries[search.found[0]]
    }

    #[test]
    fn an_action_is_found_by_its_words_in_any_order() {
        let app = searching("hs-words", "commit delete");
        assert_eq!(first(&app).column, "D");
        assert_eq!(first(&app).menu, ["Delete commit\u{2026}"], "its entry of the menu");
        let app = searching("hs-case", "DELETE Commit");
        assert_eq!(first(&app).column, "D", "case does not count");
        let app = searching("hs-none", "blme");
        assert_eq!(app.help_search.as_ref().unwrap().count(), Some(0));
    }

    #[test]
    fn a_key_is_found_with_its_case() {
        for text in ["key:D", "D", "key: D", "key:shift+d"] {
            let app = searching("hs-key", text);
            assert_eq!(here(&app).len(), 1, "{text}");
            assert_eq!(here(&app)[0].0, "D", "{text}");
        }
        let app = searching("hs-key-low", "key:d");
        assert!(here(&app).iter().all(|(column, _)| *column != "D"));
        for (text, column) in [("key:space", "Space"), ("space", "Space"), ("key:f5", "r, F5"), ("key:ctrl+l", "Ctrl+L")] {
            let app = searching("hs-key-name", text);
            assert_eq!(first(&app).column, column, "{text}");
        }
        // Narrowed by a word; and a key that is none finds nothing.
        let app = searching("hs-key-word", "key:/ diff");
        assert!(!here(&app).is_empty() && here(&app).iter().all(|(column, text)| *column == "/" && text.contains("diff")));
        let app = searching("hs-key-no", "key:foo");
        assert_eq!(app.help_search.as_ref().unwrap().count(), Some(0));
    }

    /// The words of other tools lead somewhere, each of them.
    #[test]
    fn other_words_for_the_same_are_known() {
        for (typed, _) in SAME {
            let app = searching("hs-same", typed);
            let search = app.help_search.as_ref().unwrap();
            assert!(search.count().unwrap() > 0, "{typed}");
            let helps = search.found.iter().any(|at| search.entries[*at].group != Group::Question);
            assert!(helps, "{typed}: not only a question");
        }
        let app = searching("hs-blame", "blame");
        assert!(first(&app).text.contains("wrote"), "{:?}", first(&app));
    }

    /// Other views and the questions come after this view, and say which
    /// view they are about; what every view says is there once.
    #[test]
    fn results_are_grouped_and_not_repeated() {
        let app = searching("hs-groups", "delete");
        let search = app.help_search.as_ref().unwrap();
        let groups: Vec<Group> = search.found.iter().map(|at| search.entries[*at].group).collect();
        assert!(groups.is_sorted());
        for group in [Group::Here, Group::Elsewhere, Group::Question] {
            assert!(groups.contains(&group), "{group:?}");
        }
        let text: Vec<String> = search.rows(74).into_iter().map(|row| row.text).collect();
        assert!(text.iter().any(|row| row.contains("Branches and Tags: delete")), "{text:#?}");
        // The view is named also where the word stands far to the right.
        assert!(text.iter().any(|row| row.contains("Branches and Tags: ...")), "{text:#?}");
        let app = searching("hs-once", "key:q");
        let search = app.help_search.as_ref().unwrap();
        let quits = search.found.iter().filter(|at| search.entries[**at].text == "quit").count();
        assert_eq!(quits, 1);
    }

    /// What only the menu has says so; a key it has and the help does not
    /// is shown.
    #[test]
    fn entries_that_are_only_in_the_menu_are_found() {
        let app = searching("hs-menu", "at this commit tags branches");
        assert_eq!((first(&app).column.as_str(), first(&app).place), ("menu (.)", None));
        let rows = app.help_search.as_ref().unwrap().rows(74);
        assert!(rows.iter().any(|row| row.text.contains("no key: only in the menu")), "{rows:#?}");
        assert!(app.context_menu.is_none() && app.show_help, "the menu itself is not opened");
        // Enter has nowhere to go from there.
        let mut app = app;
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Enter);
        assert!(app.help_results().is_some());
    }

    /// Every key a menu of the commit list names is one the help knows.
    #[test]
    fn menu_entries_are_joined_to_their_keys() {
        let app = searching("hs-join", "x");
        let search = app.help_search.as_ref().unwrap();
        let with = |column: &str| -> Vec<&str> {
            (search.entries.iter())
                .filter(|entry| entry.group == Group::Here && entry.column == column)
                .flat_map(|entry| entry.menu.iter().map(String::as_str))
                .collect()
        };
        assert_eq!(with("e"), ["Edit commit\u{2026}"]);
        assert_eq!(with("C"), ["Squash from here\u{2026}"]);
        assert_eq!(with("B / T"), ["New branch here\u{2026}", "New tag here\u{2026}"]);
        assert_eq!(with("F"), ["Pull into the current branch"]);
    }

    /// Typing, keeping, opening, and Esc back one step at a time.
    #[test]
    fn keys_go_through_the_search_one_step_at_a_time() {
        // h, q, j and ? are text while typing.
        let mut app = searching("hs-keys", "hqj?");
        assert!(app.show_help && app.help_typing());
        assert_eq!(app.help_search.as_ref().unwrap().text, "hqj?");
        press(&mut app, KeyCode::Esc);
        assert!(app.show_help && app.help_search.is_none(), "the help again");

        press(&mut app, KeyCode::Char('/'));
        type_in(&mut app, "delete");
        press(&mut app, KeyCode::Enter);
        assert!(!app.help_typing() && app.help_results().is_some());
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.help_search.as_ref().unwrap().selected, 1);
        press(&mut app, KeyCode::Char('g'));
        press(&mut app, KeyCode::Enter);
        // The help of the list, the entry on screen and marked.
        let (title, lines, marked) = app.help_page().unwrap();
        assert_eq!(title, "Commit List Help");
        assert!(lines[marked.start].starts_with("D "), "{:?}", lines[marked.start]);
        assert!(screen(&mut app, 120, 40).join("\n").contains("delete the selected commit"));
        press(&mut app, KeyCode::Esc);
        assert!(app.help_results().is_some(), "the results again");
        press(&mut app, KeyCode::Esc);
        assert!(app.show_help && app.help_search.is_none());
        press(&mut app, KeyCode::Esc);
        assert!(!app.show_help);
        // Closed from the results: the next help starts without a search.
        press(&mut app, KeyCode::Char('h'));
        press(&mut app, KeyCode::Char('/'));
        type_in(&mut app, "pull");
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('q'));
        assert!(!app.show_help && app.help_search.is_none());
    }

    /// Enter on a question shows its answer.
    #[test]
    fn a_question_opens_its_answer() {
        let mut app = searching("hs-faq", "terminal was killed");
        press(&mut app, KeyCode::Char('G'));
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('G'));
        press(&mut app, KeyCode::Char('g'));
        press(&mut app, KeyCode::Enter);
        // `G` above was typed: the text is another one now, with nothing found.
        assert_eq!(app.help_search.as_ref().unwrap().text, "terminal was killedG");
        let mut app = searching("hs-faq2", "terminal is broken");
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Enter);
        let (title, lines, _) = app.help_page().unwrap();
        assert!(title.starts_with("Question 6."), "{title}");
        assert!(lines.join(" ").contains("run reset"), "{lines:?}");
    }

    /// The question stands out from its answer: in the colour of the
    /// headings, all its rows, and a blank row before the answer.
    #[test]
    fn an_opened_question_looks_like_a_heading() {
        use ratatui::style::{Color, Modifier};
        for (width, rows) in [(150, 1), (80, 2)] {
            let mut app = searching("hs-faq-look", "darker pieces in the red and green");
            screen(&mut app, width, 40);
            press(&mut app, KeyCode::Enter);
            press(&mut app, KeyCode::Enter);
            let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 40)).unwrap();
            terminal.draw(|frame| crate::ui::render(frame, &mut app)).unwrap();
            let buffer = terminal.backend().buffer();
            let popup = app.help_popup_rect().unwrap();
            let row = |at: u16| -> String {
                (popup.x + 1..popup.right() - 1).map(|x| buffer[(x, popup.y + 1 + at)].symbol()).collect()
            };
            assert!(row(0).contains("What are the darker pieces"), "{}", row(0));
            for at in 0..rows {
                let cell = &buffer[(popup.x + 3, popup.y + 1 + at)];
                assert!(cell.fg == Color::LightCyan && cell.modifier.contains(Modifier::BOLD), "{width}: {}", row(at));
            }
            assert_eq!(row(rows).trim(), "", "{width}: a blank row");
            assert!(!row(rows + 1).trim().is_empty());
            assert_eq!(buffer[(popup.x + 3, popup.y + 2 + rows)].fg, Color::Reset, "the answer");
        }
    }

    /// A click selects, a double click opens; the wheel scrolls and the
    /// selected result stays; a paste goes into the text.
    #[test]
    fn the_search_is_worked_with_the_mouse_and_takes_a_paste() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        let mut app = searching("hs-mouse", "");
        app.handle_paste("com\nmit".into());
        assert_eq!(app.help_search.as_ref().unwrap().text, "commit");
        screen(&mut app, 120, 40);
        let popup = app.help_popup_rect().unwrap();
        let mouse = |app: &mut App, kind, row| {
            app.handle_mouse(MouseEvent { kind, column: popup.x + 20, row, modifiers: KeyModifiers::NONE });
        };
        let wheel = |app: &mut App| mouse(app, MouseEventKind::ScrollDown, popup.y + 5);
        wheel(&mut app);
        let search = app.help_search.as_ref().unwrap();
        assert_eq!((search.scroll, search.selected, search.typing), (3, 0, true));

        let left = MouseEventKind::Down(MouseButton::Left);
        mouse(&mut app, left, popup.y + 6);
        let search = app.help_search.as_ref().unwrap();
        let clicked = search.selected;
        assert!(clicked > 0 && !search.typing);
        mouse(&mut app, left, popup.y + 6);
        let search = app.help_search.as_ref().unwrap();
        assert_eq!(search.selected, clicked, "the same one");
        assert!(search.open.is_some(), "a double click opens it");
        assert!(app.show_help);
    }

    /// The selected result is in sight, whichever it is, on any size.
    #[test]
    fn the_selected_result_is_always_on_screen() {
        for (width, height) in [(120, 40), (80, 24), (60, 14)] {
            let mut app = searching("hs-sight", "commit");
            screen(&mut app, width, height);
            press(&mut app, KeyCode::Enter);
            let count = app.help_search.as_ref().unwrap().count().unwrap();
            assert!(count > 40);
            for at in 0..count {
                let text = screen(&mut app, width, height).join("\n");
                assert!(text.contains("\u{2502}> "), "{width}x{height}, result {at}:\n{text}");
                press(&mut app, KeyCode::Char('j'));
            }
        }
    }
}

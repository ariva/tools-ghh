//! Search over the loaded commit list (`Mode::Search`): field state,
//! execution and autocomplete.

use std::collections::HashSet;

/// The inputs of the search popup, in the order they are walked. `Quick`
/// looks in hash, message, author and date at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchField {
    Quick,
    Hash,
    Message,
    Author,
    DateFrom,
    DateTo,
    File,
    /// A text the commit adds or removes.
    Code,
    Branch,
    Tag,
}

/// The text of every input, by `SearchField::index`.
pub type Inputs = [String; SearchField::ALL.len()];

impl SearchField {
    /// Every field, in popup order; `index()` is the position here.
    pub const ALL: [Self; 10] = [
        Self::Quick,
        Self::Hash,
        Self::Message,
        Self::Author,
        Self::DateFrom,
        Self::DateTo,
        Self::File,
        Self::Code,
        Self::Branch,
        Self::Tag,
    ];

    /// Name of the field as the popup (and its error messages) shows it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Quick => "Quick search",
            Self::Hash => "Hash",
            Self::Message => "Message",
            Self::Author => "Author",
            Self::DateFrom => "Date from",
            Self::DateTo => "Date to",
            Self::File => "Modified file",
            Self::Code => "Changed code",
            Self::Branch => "Branch",
            Self::Tag => "Tag",
        }
    }

    /// Slot of this field in `SearchState::values`.
    pub fn index(self) -> usize {
        match self {
            Self::Quick => 0,
            Self::Hash => 1,
            Self::Message => 2,
            Self::Author => 3,
            Self::DateFrom => 4,
            Self::DateTo => 5,
            Self::File => 6,
            Self::Code => 7,
            Self::Branch => 8,
            Self::Tag => 9,
        }
    }
}

/// The two buttons after the text of a field in the search popup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldButton {
    /// `[ OR ]`: adds the joiner for one more alternative.
    Or,
    /// `[ clear ]`: empties the field, or drops its last alternative.
    Clear,
}

/// The search of one view: what is typed in the popup and the outcome
/// of the last executed search. A merge view keeps the one of the list
/// outside it (`DrillFrame::outer_search`) while it is open: every view
/// has its own.
#[derive(Debug, Clone, Default)]
pub struct SearchResult {
    /// The inputs, as `SearchState::values`.
    pub values: Inputs,
    pub file_action: FileAction,
    pub file_full_history: bool,
    pub matches: Vec<usize>,
    pub match_pos: usize,
    pub filter_active: bool,
    pub active_file_patterns: Vec<String>,
    pub executed_terms: Option<ExecutedTerms>,
}

/// Everything the search popup and the result navigation keep: the typed
/// inputs, where the cursor is, and the outcome of the last executed search.
#[derive(Debug, Clone)]
pub struct SearchState {
    /// Text of each input, indexed by `SearchField::index`.
    pub values: Inputs,
    /// The input that has the focus (while no bottom button has it).
    pub field: SearchField,
    /// Cursor in the focused input, in chars (not bytes).
    pub cursor: usize,
    /// Commit indices the last executed search found, ascending.
    pub matches: Vec<usize>,
    /// Which of `matches` n/N stand on.
    pub match_pos: usize,
    /// When set, the commit list shows only `matches` (z toggles).
    pub filter_active: bool,
    /// Focused bottom slot (0 Search, 1 Cancel, 2 Reset/Undo Reset, 3 Help,
    /// 4 full-history checkbox, 5 file action); None = fields.
    pub button_focus: Option<usize>,
    /// The button of the focused field that has the focus instead of its
    /// text (`→` at the end of the text goes there, `←` comes back).
    pub field_button: Option<FieldButton>,
    /// Inputs saved by Reset; present = "Undo Reset" shown. Any typing drops it.
    pub reset_backup: Option<Inputs>,
    /// Message shown inside the popup (no matches / search errors). The
    /// status line is hidden behind the popup, so errors must live here.
    pub notice: Option<String>,
    /// Inputs as they were when the popup opened; Cancel/Esc restores them,
    /// a successful Search keeps the edits.
    pub open_backup: Option<Inputs>,
    /// File patterns of the EXECUTED search (empty = no file pattern):
    /// drives the A/M/D/R letters on matched rows.
    pub active_file_patterns: Vec<String>,
    /// The matches are what a file search had found when it was stopped
    /// or failed: more commits may match.
    pub partial: bool,
    /// (field, query, commit count) → ranked suggestions. Rendering runs per
    /// frame; the commit-derived fields scan the whole list, so results are
    /// cached until the query (or the list) changes.
    pub suggestion_cache: Option<SuggestionCache>,
    /// Whole active-field value selected (double-click): Backspace/Delete
    /// clears it, typing replaces it, anything else deselects.
    pub select_all: bool,
    /// First candidate shown on the suggestions page ("..." advances it;
    /// reset whenever suggestions recompute).
    pub suggestion_page_start: usize,
    /// Non-wildcard OR parts of the EXECUTED search, per category — drives
    /// match highlighting in the list and details (derived display state).
    pub executed_terms: Option<ExecutedTerms>,
    /// File search runs git log --full-history (finds files changed in
    /// merges, slower). Checkbox in the popup, on by default.
    pub file_full_history: bool,
    /// File search filters on this change action (All = any).
    pub file_action: FileAction,
    /// A merge view is open: the search looks at its commits only. The
    /// merge and the commit indices of the view, sorted. Set when the
    /// popup opens and when a search runs; `None` = the whole repository.
    pub scope: Option<(String, Vec<usize>)>,
}

/// Which change action file search filters on (git --diff-filter).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileAction {
    /// No filter: any change to the file counts.
    #[default]
    All,
    Added,
    Modified,
    Deleted,
    Renamed,
}

impl FileAction {
    /// In the order the popup offers them.
    pub const ALL: [FileAction; 5] = [
        FileAction::All,
        FileAction::Added,
        FileAction::Modified,
        FileAction::Deleted,
        FileAction::Renamed,
    ];
    /// Letter for `git log --diff-filter`; `None` = no filter.
    pub fn diff_filter(self) -> Option<char> {
        match self {
            FileAction::All => None,
            FileAction::Added => Some('A'),
            FileAction::Modified => Some('M'),
            FileAction::Deleted => Some('D'),
            FileAction::Renamed => Some('R'),
        }
    }
    /// The action after this one, wrapping around (Enter / Space / `→`
    /// on its slot).
    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|a| *a == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }
    /// The action before this one, wrapping around (`←` on its slot).
    pub fn previous(self) -> Self {
        let i = Self::ALL.iter().position(|a| *a == self).unwrap_or(0);
        Self::ALL[(i + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

/// Cached fuzzy suggestions: (field, query, commits len, ranked candidates
/// with matched char positions).
pub type SuggestionCache = (SearchField, String, usize, Vec<(String, Vec<usize>)>);

/// Pure cursor+string edits for the popup inputs — no App, direct tests.
/// Each op returns the new (value, cursor).
pub mod input_edit {
    use super::{date_digits_plausible, format_date_digits, or_separator_flags};

    /// Is position `p` strictly inside a " OR " joiner (joiner chars on both
    /// sides)? The cursor must not come to rest there.
    fn inside_joiner(chars: &[char], flags: &[bool], p: usize) -> bool {
        p > 0
            && p < chars.len()
            && flags.get(p).copied().unwrap_or(false)
            && flags.get(p - 1).copied().unwrap_or(false)
    }

    /// One cursor step that hops a whole " OR " joiner as a unit.
    pub fn step_cursor(value: &str, cursor: usize, forward: bool) -> usize {
        let chars: Vec<char> = value.chars().collect();
        let flags = or_separator_flags(&chars);
        if forward {
            let mut p = (cursor + 1).min(chars.len());
            while inside_joiner(&chars, &flags, p) {
                p += 1;
            }
            p.min(chars.len())
        } else {
            let mut p = cursor.saturating_sub(1);
            while inside_joiner(&chars, &flags, p) {
                p -= 1;
            }
            p
        }
    }

    /// Backspace; with `atomic_or`, a cursor right after " OR " removes the
    /// whole separator (joining the neighbouring texts).
    pub fn backspace(value: &str, cursor: usize, atomic_or: bool) -> (String, usize) {
        if cursor == 0 {
            return (value.to_string(), 0);
        }
        let mut chars: Vec<char> = value.chars().collect();
        let c = cursor.min(chars.len());
        if atomic_or && c >= 4 && chars[c - 4..c] == [' ', 'O', 'R', ' '] {
            chars.drain(c - 4..c);
            (chars.into_iter().collect(), c - 4)
        } else {
            chars.remove(c - 1);
            (chars.into_iter().collect(), c - 1)
        }
    }

    /// Delete the char under the cursor; nothing at the end of the value.
    pub fn delete(value: &str, cursor: usize) -> (String, usize) {
        let mut chars: Vec<char> = value.chars().collect();
        if cursor < chars.len() {
            chars.remove(cursor);
        }
        (chars.into_iter().collect(), cursor)
    }

    /// Insert `ch` at the cursor; the cursor ends up after it.
    pub fn insert(value: &str, cursor: usize, ch: char) -> (String, usize) {
        let mut chars: Vec<char> = value.chars().collect();
        let at = cursor.min(chars.len());
        chars.insert(at, ch);
        (chars.into_iter().collect(), at + 1)
    }

    /// Masked date input: a digit extends the date if it can still lead to a
    /// real date (dashes appear on their own); anything else is swallowed
    /// (None). Cursor is pinned at the end by the caller.
    pub fn date_input(value: &str, ch: char) -> Option<String> {
        if !ch.is_ascii_digit() {
            return None;
        }
        let extended: String = format!("{value}{ch}")
            .chars()
            .filter(char::is_ascii_digit)
            .collect();
        date_digits_plausible(&extended).then(|| format_date_digits(&extended))
    }

    /// Backspace/Delete on a date drop the LAST digit (masked input).
    pub fn date_backspace(value: &str) -> String {
        let digits: String = value.chars().filter(char::is_ascii_digit).collect();
        let trimmed: String = digits
            .chars()
            .take(digits.chars().count().saturating_sub(1))
            .collect();
        format_date_digits(&trimmed)
    }
}

/// Parsed, executable form of the popup inputs — pure data, no App/git.
/// `parse` validates; `matches` is the per-commit predicate (ref/file hash
/// sets are resolved by the caller, which needs the repo).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SearchQuery {
    /// OR parts per text field; an empty list = the field does not restrict.
    pub quick: Vec<String>,
    pub hash: Vec<String>,
    pub message: Vec<String>,
    pub author: Vec<String>,
    /// Pathspecs for git, from " OR " and comma separated input.
    pub file_patterns: Vec<String>,
    /// Text the commit adds or removes, as typed: no alternatives and no
    /// wildcards, both can be part of code.
    pub code: Option<String>,
    /// Inclusive bounds as "YYYY-MM-DD"; they compare as text.
    pub date_start: Option<String>,
    pub date_end: Option<String>,
}

/// The non-empty, trimmed parts of an " OR "-joined input.
fn split_or(raw: &str) -> Vec<String> {
    raw.split(" OR ")
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

impl SearchQuery {
    /// Turn the popup inputs into a query. Err carries the text to show in
    /// the popup: an invalid date, or nothing typed at all. Branch and Tag
    /// are not part of the query: the caller resolves them to hash sets.
    pub fn parse(values: &Inputs) -> Result<SearchQuery, String> {
        // From empty + To empty = no bound; To empty = from..now; From empty
        // = ..to. Both set = inclusive range.
        let (date_start, date_end) = match (
            validate_date(&values[SearchField::DateFrom.index()]),
            validate_date(&values[SearchField::DateTo.index()]),
        ) {
            (Ok(start), Ok(end)) => (start, end),
            (Err(err), _) | (_, Err(err)) => return Err(err),
        };
        if values.iter().all(|value| value.trim().is_empty()) {
            return Err("Enter search text.".into());
        }
        Ok(SearchQuery {
            quick: split_or(values[SearchField::Quick.index()].trim()),
            hash: split_or(values[SearchField::Hash.index()].trim()),
            message: split_or(values[SearchField::Message.index()].trim()),
            author: split_or(values[SearchField::Author.index()].trim()),
            // Comma-separated patterns are OR'd (git treats multiple
            // pathspecs as union).
            file_patterns: values[SearchField::File.index()]
                .split(" OR ")
                .flat_map(|part| part.split(','))
                .map(str::trim)
                .filter(|pattern| !pattern.is_empty())
                .map(str::to_string)
                .collect(),
            code: Some(values[SearchField::Code.index()].trim())
                .filter(|text| !text.is_empty())
                .map(str::to_string),
            date_start,
            date_end,
        })
    }

    /// Highlight terms for the executed query (derived, not stored twice).
    pub fn executed_terms(&self) -> ExecutedTerms {
        ExecutedTerms {
            quick: self.quick.clone(),
            hash: self.hash.clone(),
            message: self.message.clone(),
            author: self.author.clone(),
            file: self.file_patterns.clone(),
            code: self.code.clone(),
            date_bounded: self.date_start.is_some() || self.date_end.is_some(),
        }
    }

    /// Per-commit predicate: every populated dimension must hold (AND);
    /// OR parts within a dimension match any. `git_hashes`: the commits git
    /// found for the file and the code, which are not looked at here.
    pub fn matches(
        &self,
        commit: &git::CommitInfo,
        git_hashes: Option<&std::collections::HashSet<String>>,
        branch_hashes: Option<&std::collections::HashSet<String>>,
        tag_hashes: Option<&std::collections::HashSet<String>>,
    ) -> bool {
        // The first 10 chars are the day ("YYYY-MM-DD"): bounds are whole days.
        let date = commit.date_display_text();
        let date_key = date.get(..10).unwrap_or(date.as_ref());
        let quick_match = self.quick.is_empty()
            || self.quick.iter().any(|part| {
                wildcard_or_contains(&commit.hash, part)
                    || wildcard_or_contains(commit.short_hash(), part)
                    || wildcard_or_contains(&commit.message, part)
                    || wildcard_or_contains(&commit.author_name, part)
                    || wildcard_or_contains(date.as_ref(), part)
            });
        quick_match
            && (self.hash.is_empty()
                || self.hash.iter().any(|part| {
                    wildcard_or_contains(&commit.hash, part)
                        || wildcard_or_contains(commit.short_hash(), part)
                }))
            && (self.message.is_empty()
                || self
                    .message
                    .iter()
                    .any(|part| wildcard_or_contains(&commit.message, part)))
            && (self.author.is_empty()
                || self
                    .author
                    .iter()
                    .any(|part| wildcard_or_contains(&commit.author_name, part)))
            && self
                .date_start
                .as_ref()
                .is_none_or(|start| date_key >= start.as_str())
            && self
                .date_end
                .as_ref()
                .is_none_or(|end| date_key <= end.as_str())
            && git_hashes.is_none_or(|hashes| hashes.contains(&commit.hash))
            && branch_hashes.is_none_or(|hashes| hashes.contains(&commit.hash))
            && tag_hashes.is_none_or(|hashes| hashes.contains(&commit.hash))
    }
}

/// Indices of items satisfying `pred`, scanned in parallel chunks that keep
/// index order (568k commits: ~360 ms serial -> well under 100 ms).
pub fn parallel_filter_indices<T: Sync>(
    items: &[T],
    pred: impl Fn(&T) -> bool + Sync,
) -> Vec<usize> {
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 8);
    // max(1): `chunks(0)` panics on an empty list.
    let chunk_size = items.len().div_ceil(workers).max(1);
    let per_chunk: Vec<Vec<usize>> = std::thread::scope(|s| {
        let handles: Vec<_> = items
            .chunks(chunk_size)
            .enumerate()
            .map(|(chunk_no, chunk)| {
                let pred = &pred;
                s.spawn(move || {
                    chunk
                        .iter()
                        .enumerate()
                        .filter(|(_, item)| pred(item))
                        .map(|(i, _)| chunk_no * chunk_size + i)
                        .collect()
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().expect("search worker panicked"))
            .collect()
    });
    per_chunk.concat()
}

/// What the last executed search looked for, split for highlighting.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExecutedTerms {
    pub quick: Vec<String>,
    pub hash: Vec<String>,
    pub message: Vec<String>,
    pub author: Vec<String>,
    pub file: Vec<String>,
    /// The text of a code search: the find bar of the diff takes it.
    pub code: Option<String>,
    /// A From/To date bound was active — mark the day part of date lines.
    pub date_bounded: bool,
}

impl ExecutedTerms {
    /// Terms to mark in a commit message (Quick looks there too).
    pub fn for_message(&self) -> Vec<&str> {
        self.message
            .iter()
            .chain(&self.quick)
            .map(String::as_str)
            .collect()
    }
    /// Terms to mark in a hash.
    pub fn for_hash(&self) -> Vec<&str> {
        self.hash
            .iter()
            .chain(&self.quick)
            .map(String::as_str)
            .collect()
    }
    /// Terms to mark in an author name.
    pub fn for_author(&self) -> Vec<&str> {
        self.author
            .iter()
            .chain(&self.quick)
            .map(String::as_str)
            .collect()
    }
    /// File patterns of the search; Quick does not look at files.
    pub fn for_file(&self) -> Vec<&str> {
        self.file.iter().map(String::as_str).collect()
    }
    /// Ranges to mark in a "YYYY-MM-DD HH:MM" date text: quick-term hits,
    /// plus the day part when a date bound filtered this search.
    pub fn date_ranges(&self, date_text: &str) -> Vec<(usize, usize)> {
        let mut ranges = match_ranges(
            date_text,
            &self.quick.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        if self.date_bounded && date_text.len() >= 10 {
            ranges.push((0, 10));
            ranges.sort_unstable();
            let mut merged: Vec<(usize, usize)> = Vec::new();
            for (start, end) in ranges {
                match merged.last_mut() {
                    Some(last) if start <= last.1 => last.1 = last.1.max(end),
                    _ => merged.push((start, end)),
                }
            }
            return merged;
        }
        ranges
    }
}

/// Char ranges of `text` matching any term (case-insensitive substring;
/// wildcard terms are skipped). Overlaps merged, sorted.
/// Ranges to mark in `shown`, a file path as a Files column draws it
/// (`full` is the whole path): nothing unless the file search for
/// `patterns` finds the file. The typed text is marked; the whole path
/// when it is not there as typed (a wildcard, a shortened path).
pub fn file_hit_ranges(shown: &str, full: &str, patterns: &[&str]) -> Vec<(usize, usize)> {
    // ponytail: the patterns are compiled for every row of every frame;
    // keep the compiled pathspec with the search if a profile shows it.
    let owned: Vec<String> = patterns.iter().map(|pattern| pattern.to_string()).collect();
    if crate::git::first_matching_path(&owned, [full]).is_none() {
        return Vec::new();
    }
    let typed: Vec<&str> = (patterns.iter())
        .map(|pattern| pattern.strip_prefix('/').unwrap_or(pattern))
        .collect();
    let ranges = match_ranges(shown, &typed);
    match ranges.is_empty() {
        true => vec![(0, shown.trim_end().chars().count())],
        false => ranges,
    }
}

pub fn match_ranges(text: &str, terms: &[&str]) -> Vec<(usize, usize)> {
    let lower: Vec<char> = text.to_lowercase().chars().collect();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for term in terms {
        if term.is_empty() || term.contains(['*', '?']) {
            continue;
        }
        let needle: Vec<char> = term.to_lowercase().chars().collect();
        if needle.len() > lower.len() {
            continue;
        }
        for start in 0..=lower.len() - needle.len() {
            if lower[start..start + needle.len()] == needle[..] {
                ranges.push((start, start + needle.len()));
            }
        }
    }
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in ranges {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}

impl Default for SearchState {
    fn default() -> Self {
        Self {
            values: Default::default(),
            field: SearchField::Quick,
            cursor: 0,
            partial: false,
            matches: Vec::new(),
            match_pos: 0,
            filter_active: false,
            button_focus: None,
            field_button: None,
            reset_backup: None,
            notice: None,
            open_backup: None,
            active_file_patterns: Vec::new(),
            suggestion_cache: None,
            select_all: false,
            suggestion_page_start: 0,
            executed_terms: None,
            file_full_history: true,
            file_action: FileAction::default(),
            scope: None,
        }
    }
}

impl SearchState {
    /// Text of one input.
    pub fn value(&self, field: SearchField) -> &str {
        &self.values[field.index()]
    }

    /// Text of the focused input, to edit. The caller keeps `cursor` valid.
    pub fn value_mut(&mut self) -> &mut String {
        &mut self.values[self.field.index()]
    }

    /// Focus an input: the cursor goes to its end and a whole-value
    /// selection is dropped (the pre-filled "Date to" below is the exception).
    pub fn set_field(&mut self, field: SearchField) {
        self.field = field;
        self.select_all = false;
        self.field_button = None;
        // Focusing an empty "Date to" pre-fills it with "Date from" (edit a
        // copied date instead of typing one). When From is empty too, the
        // END token shows instead.
        if field == SearchField::DateTo
            && self.value(SearchField::DateTo).is_empty()
            && !self.value(SearchField::DateFrom).trim().is_empty()
        {
            self.values[SearchField::DateTo.index()] =
                self.value(SearchField::DateFrom).trim().to_string();
            // Pre-filled value arrives SELECTED: typing replaces it wholesale
            // (no "2024-01-152..." appends), Backspace clears it.
            self.select_all = true;
        }
        self.cursor = self.value(field).chars().count();
    }

    /// Forget the result of the last search (matches, highlight terms, file
    /// letters). The inputs and `filter_active` are left alone: a caller
    /// that had the filter on turns it off and rebuilds the rows.
    pub fn clear_matches(&mut self) {
        self.partial = false;
        self.matches.clear();
        self.match_pos = 0;
        self.active_file_patterns.clear();
        self.executed_terms = None;
    }

    /// The search of the view that is left behind: its result out of
    /// the state, which is left without one, and a copy of its inputs.
    /// The inputs stay too: the view entered starts with the same.
    pub fn take_result(&mut self) -> SearchResult {
        SearchResult {
            values: self.values.clone(),
            file_action: self.file_action,
            file_full_history: self.file_full_history,
            matches: std::mem::take(&mut self.matches),
            match_pos: std::mem::take(&mut self.match_pos),
            filter_active: std::mem::take(&mut self.filter_active),
            active_file_patterns: std::mem::take(&mut self.active_file_patterns),
            executed_terms: self.executed_terms.take(),
        }
    }

    /// This search instead of the one the state has: inputs and result.
    pub fn put_result(&mut self, result: SearchResult) {
        self.values = result.values;
        self.file_action = result.file_action;
        self.file_full_history = result.file_full_history;
        // Both were about the inputs that just went.
        self.reset_backup = None;
        self.suggestion_cache = None;
        self.matches = result.matches;
        self.match_pos = result.match_pos;
        self.filter_active = result.filter_active;
        self.active_file_patterns = result.active_file_patterns;
        self.executed_terms = result.executed_terms;
    }

    /// Put `n`/`N` on the match nearest to commit `near` in the list (the
    /// first match without one) and give its commit index. Of two
    /// equally near the lower one. `None` without matches.
    pub fn stand_near(&mut self, near: Option<usize>) -> Option<usize> {
        // ponytail: near by index in the whole list. In a list with
        // collapsed branches or a filter the nearest row on screen can
        // be another match; count rows of `visible` if that is missed.
        let near = near.unwrap_or(0);
        let below = self.matches.partition_point(|&idx| idx < near);
        let above = below.checked_sub(1);
        self.match_pos = match (above, self.matches.get(below)) {
            (Some(above), Some(&idx)) if idx - near > near - self.matches[above] => above,
            (Some(above), None) => above,
            _ => below,
        };
        self.matches.get(self.match_pos).copied()
    }

    /// Step to the next (or previous) match, wrapping around; returns its
    /// commit index. `None` without matches.
    pub fn next_match(&mut self, forward: bool) -> Option<usize> {
        if self.matches.is_empty() {
            return None;
        }
        if forward {
            self.match_pos = (self.match_pos + 1) % self.matches.len();
        } else if self.match_pos == 0 {
            self.match_pos = self.matches.len() - 1;
        } else {
            self.match_pos -= 1;
        }
        self.matches.get(self.match_pos).copied()
    }

    /// Fields that take multiple `` OR ``-joined values (the [OR] button
    /// appends the separator). File additionally still accepts commas.
    pub fn multi_value_separator(field: SearchField) -> Option<&'static str> {
        match field {
            SearchField::DateFrom | SearchField::DateTo | SearchField::Code => None,
            _ => Some(" OR "),
        }
    }

    /// Where `←` / `→` take the cursor: one character on, over a joiner as
    /// a whole. In a field without alternatives " OR " is plain text.
    fn stepped_cursor(&self, forward: bool) -> usize {
        match (Self::multi_value_separator(self.field), forward) {
            (Some(_), _) => input_edit::step_cursor(self.value(self.field), self.cursor, forward),
            (None, true) => (self.cursor + 1).min(self.value(self.field).chars().count()),
            (None, false) => self.cursor.saturating_sub(1),
        }
    }

    /// The focused field shows `[ OR ]`: alternatives can be joined in
    /// it and there is one to join to. Right after an " OR " there is
    /// none: two joiners in a row make no sense.
    pub fn or_button_shown(&self) -> bool {
        Self::multi_value_separator(self.field).is_some() && !self.active_prefix().trim().is_empty()
    }

    /// The focused field keeps the place of `[ OR ]` after its text:
    /// alternatives can be joined in it and it is not empty. The place
    /// holds the button, or, right after a joiner, the mark that says
    /// "the next alternative is typed here".
    pub fn or_slot_shown(&self) -> bool {
        Self::multi_value_separator(self.field).is_some() && !self.value(self.field).is_empty()
    }

    /// The row of the focused field shows `[ clear ]`: it has text. The
    /// two dates share a row and one button.
    pub fn clear_button_shown(&self) -> bool {
        match self.field {
            SearchField::DateFrom | SearchField::DateTo => {
                !self.value(SearchField::DateFrom).is_empty() || !self.value(SearchField::DateTo).is_empty()
            }
            field => !self.value(field).is_empty(),
        }
    }

    /// The text autocomplete matches against: the whole value, except for
    /// multi-value fields where it is the segment after the last separator
    /// (File: comma counts as a separator too).
    pub fn active_prefix(&self) -> &str {
        let value = self.value(self.field);
        match Self::multi_value_separator(self.field) {
            Some(sep) => {
                let tail = value.rsplit(sep).next().unwrap_or(value);
                let tail = if self.field == SearchField::File {
                    tail.rsplit(',').next().unwrap_or(tail)
                } else {
                    tail
                };
                tail.trim_start()
            }
            None => value,
        }
    }
}

/// fzf-style multi-term fuzzy ranking for path candidates. Every whitespace-
/// separated query term must match (any order); contiguous substring matches
/// rank far above scattered subsequences, earlier and shorter matches rank
/// higher. Returns up to `limit` candidates, best first, with the matched
/// char positions for highlighting.
pub fn fuzzy_rank<'a>(
    candidates: impl Iterator<Item = &'a str>,
    query: &str,
    limit: usize,
) -> Vec<(String, Vec<usize>)> {
    fuzzy_rank_scored(candidates, query, limit, false)
        .into_iter()
        .map(|(_, candidate, positions)| (candidate, positions))
        .collect()
}

/// Like [`fuzzy_rank`] but keeps the scores, so per-chunk results from a
/// parallel scan can be merged and re-ranked.
/// `substring_only` disables the scattered-subsequence fallback — right for
/// hex hashes, where "abc" would otherwise match almost everything.
pub fn fuzzy_rank_scored<'a>(
    candidates: impl Iterator<Item = &'a str>,
    query: &str,
    limit: usize,
    substring_only: bool,
) -> Vec<(i64, String, Vec<usize>)> {
    let terms: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut seen: HashSet<String> = HashSet::new();
    if terms.is_empty() {
        // First `limit` UNIQUE candidates: authors repeat per commit — taking
        // first-8-then-dedup collapsed to a single suggestion.
        return candidates
            .filter(|c| seen.insert(c.to_string()))
            .take(limit)
            .map(|c| (0, c.to_string(), Vec::new()))
            .collect();
    }
    let mut ranked: Vec<(i64, String, Vec<usize>)> = Vec::new();
    for candidate in candidates {
        if seen.contains(candidate) {
            continue;
        }
        let lower: Vec<char> = candidate.to_lowercase().chars().collect();
        let mut score = 0i64;
        let mut positions: Vec<usize> = Vec::new();
        let mut matched_all = true;
        for term in &terms {
            let term_chars: Vec<char> = term.chars().collect();
            // Contiguous match first (strongly preferred).
            if let Some(start) = lower
                .windows(term_chars.len().max(1))
                .position(|window| window == term_chars.as_slice())
            {
                // Earlier in the candidate is better; the bonus stops shrinking at 50.
                score += 100 - (start as i64).min(50);
                positions.extend(start..start + term_chars.len());
                continue;
            }
            if substring_only {
                matched_all = false;
                break;
            }
            // Greedy in-order subsequence fallback.
            let mut found = Vec::with_capacity(term_chars.len());
            let mut cursor = 0usize;
            for &ch in &term_chars {
                match lower[cursor..].iter().position(|&c| c == ch) {
                    Some(offset) => {
                        cursor += offset;
                        found.push(cursor);
                        cursor += 1;
                    }
                    None => break,
                }
            }
            if found.len() == term_chars.len() {
                let spread = found.last().copied().unwrap_or(0) as i64
                    - found.first().copied().unwrap_or(0) as i64;
                // The tighter the scattered chars sit, the better.
                score += 40 - spread.min(30);
                positions.extend(found);
            } else {
                matched_all = false;
                break;
            }
        }
        if !matched_all {
            continue;
        }
        // Of the candidates that match as well, the shortest first.
        score = score * 1024 - (lower.len() as i64).min(1023);
        positions.sort_unstable();
        positions.dedup();
        seen.insert(candidate.to_string());
        ranked.push((score, candidate.to_string(), positions));
    }
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    ranked.truncate(limit);
    ranked
}

/// A multi-value input parsed into structure: text segments joined by
/// `` OR `` tokens. The string stays the storage (editing machinery is
/// untouched); this is the DERIVED lens every consumer goes through — the
/// renderer (coloring), the mouse (cursor snapping) and the
/// remove-this-OR confirm via [`OrSegments::remove_segment`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrSegment {
    /// Char range of the `` OR `` joiner BEFORE this segment (None = first).
    pub joiner: Option<std::ops::Range<usize>>,
    /// Char range of the segment's text.
    pub text: std::ops::Range<usize>,
}

/// All segments of one input value, in order. There is always at least
/// one: an empty value is a single empty segment.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OrSegments {
    pub segments: Vec<OrSegment>,
}

impl OrSegments {
    /// Split at every exact " OR " (upper case, one space each side).
    pub fn parse(chars: &[char]) -> Self {
        let mut segments = Vec::new();
        let mut seg_start = 0usize;
        let mut joiner: Option<std::ops::Range<usize>> = None;
        let mut i = 0;
        while i + 4 <= chars.len() {
            if chars[i] == ' ' && chars[i + 1] == 'O' && chars[i + 2] == 'R' && chars[i + 3] == ' '
            {
                segments.push(OrSegment {
                    joiner: joiner.take(),
                    text: seg_start..i,
                });
                joiner = Some(i..i + 4);
                seg_start = i + 4;
                i += 4;
            } else {
                i += 1;
            }
        }
        segments.push(OrSegment {
            joiner,
            text: seg_start..chars.len(),
        });
        Self { segments }
    }

    /// Char flags marking every char belonging to a joiner.
    pub fn joiner_flags(&self, len: usize) -> Vec<bool> {
        let mut flags = vec![false; len];
        for segment in &self.segments {
            if let Some(joiner) = &segment.joiner {
                for flag in &mut flags[joiner.clone()] {
                    *flag = true;
                }
            }
        }
        flags
    }

    /// Remove segment `i` together with its
    /// adjacent joiner (the one before it; for the first segment, the one
    /// after). Returns the new value.
    pub fn remove_segment(&self, value: &str, i: usize) -> String {
        let chars: Vec<char> = value.chars().collect();
        let Some(segment) = self.segments.get(i) else {
            return value.to_string();
        };
        let (cut_start, cut_end) = match &segment.joiner {
            Some(joiner) => (joiner.start, segment.text.end),
            None => {
                // First segment: swallow the joiner AFTER it, if any.
                let next_start = self
                    .segments
                    .get(i + 1)
                    .map(|next| next.text.start)
                    .unwrap_or(segment.text.end);
                (segment.text.start, next_start)
            }
        };
        chars[..cut_start].iter().chain(&chars[cut_end..]).collect()
    }
}

/// Char flags for `` OR `` joiners (thin wrapper over [`OrSegments`]).
pub fn or_separator_flags(chars: &[char]) -> Vec<bool> {
    OrSegments::parse(chars).joiner_flags(chars.len())
}

/// The match rule of every text field, case-insensitive. A plain pattern
/// matches anywhere in `value` (substring). A pattern with `*` (any run)
/// or `?` (one char) must match the WHOLE value. An empty pattern
/// matches everything.
pub fn wildcard_or_contains(value: &str, pattern: &str) -> bool {
    if pattern.is_empty() {
        return true;
    }
    // Allocation-free fast path: plain ASCII substring search. This runs once
    // per commit per searched field on a full-history scan — the allocating
    // fallback below costs >1 s on a 568k-commit repo, this costs ~50 ms.
    if !pattern.contains(['*', '?']) && value.is_ascii() && pattern.is_ascii() {
        let value = value.as_bytes();
        let pattern = pattern.as_bytes();
        return pattern.len() <= value.len()
            && value
                .windows(pattern.len())
                .any(|window| window.eq_ignore_ascii_case(pattern));
    }
    let value: Vec<char> = value.to_lowercase().chars().collect();
    let pattern: Vec<char> = pattern.to_lowercase().chars().collect();
    if !pattern.iter().any(|ch| matches!(ch, '*' | '?')) {
        return value.windows(pattern.len()).any(|window| window == pattern)
            || value.iter().eq(pattern.iter());
    }
    // Glob match by dynamic programming: states[i] = the pattern so far
    // can match the first i chars of the value.
    let mut states = vec![false; value.len() + 1];
    states[0] = true;
    for token in pattern {
        let mut next = vec![false; value.len() + 1];
        match token {
            '*' => {
                next[0] = states[0];
                for index in 1..=value.len() {
                    next[index] = states[index] || next[index - 1];
                }
            }
            '?' => {
                next[1..=value.len()].copy_from_slice(&states[..value.len()]);
            }
            literal => {
                for index in 1..=value.len() {
                    next[index] = states[index - 1] && value[index - 1] == literal;
                }
            }
        }
        states = next;
    }
    states[value.len()]
}

#[cfg(test)]
mod tests {
    use super::{SearchField, SearchState, wildcard_or_contains};

    use super::fuzzy_rank;

    #[test]
    fn substring_only_rejects_scattered_matches() {
        use super::fuzzy_rank_scored;
        let hashes = ["a1b2c3d4", "abc12345"];
        // Substring-only: "abc" matches only the contiguous run.
        let strict: Vec<String> = fuzzy_rank_scored(hashes.iter().copied(), "abc", 8, true)
            .into_iter()
            .map(|(_, c, _)| c)
            .collect();
        assert_eq!(strict, vec!["abc12345"]);
        // Fuzzy mode would also take the scattered a..b..c.
        let loose = fuzzy_rank_scored(hashes.iter().copied(), "abc", 8, false);
        assert_eq!(loose.len(), 2);
    }

    /// The Files column marks only the files the search finds: the top
    /// README for `/readme.md`, not every path with that text in it.
    #[test]
    fn only_files_the_search_finds_are_marked_in_the_files_column() {
        use super::file_hit_ranges;
        let docker = "crates/ghh/docker/README.md";
        assert_eq!(file_hit_ranges("README.md ", "README.md", &["/readme.md"]), [(0, 9)]);
        assert!(file_hit_ranges(docker, docker, &["/readme.md"]).is_empty());
        assert_eq!(file_hit_ranges(docker, docker, &["docker/readme.md"]), [(11, 27)]);
        assert!(file_hit_ranges("README.md", "README.md", &["docker/readme.md"]).is_empty());
        // A path drawn shortened, a wildcard: the whole of it.
        assert_eq!(file_hit_ranges(".../x/README.md ", "a/b/x/README.md", &["b/x/readme.md"]), [(0, 15)]);
        assert_eq!(file_hit_ranges("src/main.rs ", "src/main.rs", &["*.rs"]), [(0, 11)]);
    }

    #[test]
    fn match_ranges_case_insensitive_merged_and_wildcard_skipped() {
        use super::match_ranges;
        // Case-insensitive, all occurrences.
        assert_eq!(
            match_ranges("Fix FIX fix", &["fix"]),
            vec![(0, 3), (4, 7), (8, 11)]
        );
        // Overlapping terms merge into one range.
        assert_eq!(match_ranges("abcde", &["abc", "cde"]), vec![(0, 5)]);
        // Wildcard terms don't highlight; empty terms ignored.
        assert_eq!(
            match_ranges("abc", &["a*c", ""]),
            Vec::<(usize, usize)>::new()
        );
        assert_eq!(match_ranges("", &["x"]), Vec::<(usize, usize)>::new());
    }

    /// Quick terms are marked in hashes, messages and authors — where Quick
    /// looks — and not in file names.
    #[test]
    fn executed_terms_category_includes_quick() {
        use super::ExecutedTerms;
        let t = ExecutedTerms {
            quick: vec!["q".into()],
            hash: vec!["h".into()],
            message: vec!["m".into()],
            author: vec!["a".into()],
            file: vec!["src/f.rs".into()],
            code: None,
            date_bounded: true,
        };
        assert_eq!(t.for_message(), vec!["m", "q"]);
        assert_eq!(t.for_hash(), vec!["h", "q"]);
        assert_eq!(t.for_author(), vec!["a", "q"]);
        assert_eq!(
            t.for_file(),
            vec!["src/f.rs"],
            "quick terms don't apply to files"
        );
        // Date-bounded search marks the day part; quick hits merge in.
        assert_eq!(t.date_ranges("2020-12-25 18:31"), vec![(0, 10)]);
        let quick_hit = ExecutedTerms {
            quick: vec!["18:31".into()],
            ..Default::default()
        };
        assert_eq!(quick_hit.date_ranges("2020-12-25 18:31"), vec![(11, 16)]);
    }

    #[test]
    fn input_edit_ops_cover_joiners_and_dates() {
        use super::input_edit::{
            backspace, date_backspace, date_input, delete, insert, step_cursor,
        };
        // Cursor hops the whole " OR ".
        assert_eq!(step_cursor("alice OR bob", 9, false), 5);
        assert_eq!(step_cursor("alice OR bob", 5, true), 9);
        assert_eq!(step_cursor("ab", 0, false), 0, "clamped left");
        assert_eq!(step_cursor("ab", 2, true), 2, "clamped right");
        // Atomic OR backspace joins texts; plain mode eats one char.
        assert_eq!(backspace("alice OR bob", 9, true), ("alicebob".into(), 5));
        assert_eq!(
            backspace("alice OR bob", 9, false),
            ("alice ORbob".into(), 8)
        );
        assert_eq!(backspace("x", 0, true), ("x".into(), 0), "cursor 0 no-op");
        assert_eq!(delete("abc", 1), ("ac".into(), 1));
        assert_eq!(delete("abc", 3), ("abc".into(), 3), "past end no-op");
        assert_eq!(insert("ac", 1, 'b'), ("abc".into(), 2));
        // Date mask: digits extend with dashes, junk and impossible swallowed.
        assert_eq!(date_input("2020-1", '2'), Some("2020-12".into()));
        assert_eq!(date_input("2020-1", '9'), None, "month 19 impossible");
        assert_eq!(date_input("2020", 'x'), None);
        assert_eq!(date_backspace("2020-12"), "2020-1");
        assert_eq!(date_backspace(""), "");
    }

    #[test]
    fn search_query_parse_validates_and_splits() {
        use super::SearchQuery;
        let mut values: super::Inputs = Default::default();
        assert_eq!(
            SearchQuery::parse(&values),
            Err("Enter search text.".into())
        );

        values[SearchField::Message.index()] = "feat OR api endpoints".into();
        values[SearchField::File.index()] = "a.rs, b.rs OR c.rs".into();
        values[SearchField::DateFrom.index()] = "2020-12-25".into();
        let query = SearchQuery::parse(&values).unwrap();
        assert_eq!(query.message, vec!["feat", "api endpoints"]);
        assert_eq!(
            query.file_patterns,
            vec!["a.rs", "b.rs", "c.rs"],
            "comma AND OR split"
        );
        assert_eq!(query.date_start.as_deref(), Some("2020-12-25"));
        assert_eq!(query.date_end, None);
        assert!(query.executed_terms().date_bounded);

        values[SearchField::DateTo.index()] = "2020-13-01".into();
        assert!(
            SearchQuery::parse(&values).is_err(),
            "impossible date rejected"
        );
    }

    #[test]
    fn search_query_matches_is_pure_and_anded() {
        use super::SearchQuery;
        use std::collections::HashSet;
        let commit = crate::git::CommitInfo {
            hash: "abcdef1234567890".into(),
            message: "feat: add endpoints".into(),
            full_message: None,
            author_name: "Alice".into(),
            author_email: String::new(),
            timestamp: 1608910260, // 2020-12-25 15:31 UTC
            offset_minutes: 0,
            parent_indices: Some(vec![]),
            is_merge: false,
            graph_prefix: String::new(),
            graph_prefix_lanes: Vec::new(),
        };
        let query = SearchQuery {
            message: vec!["feat".into()],
            author: vec!["alice".into()],
            date_start: Some("2020-12-25".into()),
            date_end: Some("2020-12-25".into()),
            ..Default::default()
        };
        assert!(query.matches(&commit, None, None, None));
        // One failing dimension kills the match (AND).
        let mut wrong_author = query.clone();
        wrong_author.author = vec!["bob".into()];
        assert!(!wrong_author.matches(&commit, None, None, None));
        // A hash set restricts to membership.
        let empty: HashSet<String> = HashSet::new();
        assert!(!query.matches(&commit, Some(&empty), None, None));
        let with: HashSet<String> = [commit.hash.clone()].into_iter().collect();
        assert!(query.matches(&commit, Some(&with), None, None));
    }

    #[test]
    fn parallel_filter_indices_keeps_order() {
        use super::parallel_filter_indices;
        let items: Vec<usize> = (0..1000).collect();
        let picked = parallel_filter_indices(&items, |n| *n % 7 == 0);
        let expected: Vec<usize> = (0..1000).filter(|n| n % 7 == 0).collect();
        assert_eq!(picked, expected);
        assert!(parallel_filter_indices(&[] as &[usize], |_| true).is_empty());
    }

    #[test]
    fn file_search_metric_names_cover_modes() {
        use super::FileAction;
        use crate::app::App;
        assert_eq!(
            App::file_search_metric(true, FileAction::All),
            "search.files full+All"
        );
        assert_eq!(
            App::file_search_metric(false, FileAction::All),
            "search.files fast+All"
        );
        assert_eq!(
            App::file_search_metric(true, FileAction::Deleted),
            "search.files full+Deleted"
        );
        assert_eq!(
            App::file_search_metric(false, FileAction::Renamed),
            "search.files fast+Renamed"
        );
    }

    #[test]
    fn fuzzy_rank_multi_term_any_order() {
        let files = ["src/git/history.rs", "src/app/state.rs", "README.md"];
        let ranked = fuzzy_rank(files.iter().copied(), "hist git", 8);
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].0, "src/git/history.rs");
        // Highlight covers both terms' chars.
        assert!(!ranked[0].1.is_empty());
    }

    #[test]
    fn fuzzy_rank_prefers_contiguous_and_shorter() {
        let files = ["src/git/graph_engine.rs", "src/git/graph.rs"];
        let ranked = fuzzy_rank(files.iter().copied(), "graph", 8);
        assert_eq!(
            ranked[0].0, "src/git/graph.rs",
            "shorter contiguous match first"
        );
        assert_eq!(ranked.len(), 2);
    }

    /// Of the candidates that match as well, the shortest is first:
    /// `abc` gives `abcd`, `abcdef`, `abcd more more more`.
    #[test]
    fn fuzzy_rank_orders_equal_matches_from_short_to_long() {
        let subjects = ["abcd more more more", "x-abc", "abcdef", "a-b-c", "abcd"];
        let ranked = fuzzy_rank(subjects.iter().copied(), "abc", 8);
        let names: Vec<&str> = ranked.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["abcd", "abcdef", "abcd more more more", "x-abc", "a-b-c"]);
    }

    #[test]
    fn fuzzy_rank_subsequence_fallback_and_rejection() {
        let files = ["src/ui/screens/commit_list.rs"];
        // "uicl" is no substring but is an in-order subsequence.
        assert_eq!(fuzzy_rank(files.iter().copied(), "uicl", 8).len(), 1);
        assert!(fuzzy_rank(files.iter().copied(), "zzz", 8).is_empty());
    }

    #[test]
    fn fuzzy_rank_empty_query_lists_head() {
        let files = ["a.rs", "b.rs", "c.rs"];
        let ranked = fuzzy_rank(files.iter().copied(), "", 2);
        assert_eq!(ranked.len(), 2);
        assert!(ranked.iter().all(|(_, positions)| positions.is_empty()));
    }

    #[test]
    fn matches_contains_and_wildcards() {
        assert!(wildcard_or_contains("Fix Login Bug", "login"));
        assert!(wildcard_or_contains("Fix Login Bug", "F*B?g"));
        assert!(!wildcard_or_contains("Fix Login Bug", "logout"));
    }

    use super::{date_digits_plausible, format_date_digits};

    #[test]
    fn date_mask_formats_and_filters() {
        assert_eq!(format_date_digits("2024"), "2024");
        assert_eq!(format_date_digits("20240"), "2024-0");
        assert_eq!(format_date_digits("20240115"), "2024-01-15");
        assert_eq!(format_date_digits("2024x01!15abc"), "2024-01-15");
        assert_eq!(format_date_digits("202401159999"), "2024-01-15"); // capped
    }

    #[test]
    fn date_mask_rejects_impossible_dates() {
        assert!(date_digits_plausible("2024"));
        assert!(date_digits_plausible("20241")); // month 1x could be 10-12
        assert!(!date_digits_plausible("20242")); // month 2x impossible
        assert!(!date_digits_plausible("202400")); // month 00
        assert!(!date_digits_plausible("202413")); // month 13
        assert!(date_digits_plausible("2024013")); // day 3x could be 30/31
        assert!(!date_digits_plausible("2024014")); // day 4x impossible
        assert!(!date_digits_plausible("20240230")); // Feb 30
        assert!(date_digits_plausible("20240229")); // 2024 leap
        assert!(!date_digits_plausible("20230229")); // 2023 not leap
    }

    /// Focusing an empty "Date to" copies "Date from"; END shows only when
    /// both are empty.
    #[test]
    fn date_to_prefills_from_date_from_on_focus() {
        let mut search = SearchState::default();
        search.set_field(SearchField::DateTo);
        assert_eq!(search.value(SearchField::DateTo), "", "no From, no prefill");
        search.set_field(SearchField::DateFrom);
        *search.value_mut() = "2024-01-15".into();
        search.set_field(SearchField::DateTo);
        assert_eq!(search.value(SearchField::DateTo), "2024-01-15");
        // Non-empty To is never overwritten.
        *search.value_mut() = "2024-02-01".into();
        search.set_field(SearchField::DateFrom);
        search.set_field(SearchField::DateTo);
        assert_eq!(search.value(SearchField::DateTo), "2024-02-01");
    }

    #[test]
    fn or_segments_parse_and_remove() {
        use super::OrSegments;
        let value = "alice OR bob OR carol";
        let chars: Vec<char> = value.chars().collect();
        let parsed = OrSegments::parse(&chars);
        assert_eq!(parsed.segments.len(), 3);
        assert_eq!(&value[0..5], "alice");
        assert!(parsed.segments[0].joiner.is_none());
        assert!(parsed.segments[1].joiner.is_some());

        // Handles: removing a middle/last segment takes its LEADING joiner;
        // removing the first takes the joiner AFTER it.
        assert_eq!(parsed.remove_segment(value, 1), "alice OR carol");
        assert_eq!(parsed.remove_segment(value, 2), "alice OR bob");
        assert_eq!(parsed.remove_segment(value, 0), "bob OR carol");
        // Single segment: removal empties the value.
        let single: Vec<char> = "alice".chars().collect();
        assert_eq!(OrSegments::parse(&single).remove_segment("alice", 0), "");
    }

    /// Only the four chars of an " OR " joiner are flagged, not the text
    /// around it.
    #[test]
    fn or_separator_flags_mark_runs_only() {
        use super::or_separator_flags;
        let chars: Vec<char> = "ab OR cd".chars().collect();
        let flags = or_separator_flags(&chars);
        assert_eq!(
            flags,
            vec![false, false, true, true, true, true, false, false]
        );
        // Cursor positions 3,4,5 split the joiner (a| OR, O|R, R| ) — the
        // mouse handler skips exactly the positions where both neighbors are
        // flagged; boundaries 2 and 6 stay clickable.
        for pos in [3usize, 4, 5] {
            assert!(flags[pos] && flags[pos - 1], "pos {pos} must be inside");
        }
        assert!(!(flags[2] && flags[1]), "leading boundary clickable");
        assert!(
            !(flags.get(6).copied().unwrap_or(false) && flags[5]),
            "trailing boundary clickable"
        );
        // No false positives without the spaces.
        let plain: Vec<char> = "TORN".chars().collect();
        assert!(or_separator_flags(&plain).iter().all(|f| !f));
    }

    #[test]
    fn file_field_matches_the_segment_after_the_last_comma() {
        let mut search = SearchState::default();
        search.set_field(SearchField::File);
        *search.value_mut() = "src/main.rs, src/li".into();
        assert_eq!(search.active_prefix(), "src/li");
        // Non-File fields keep whole-value matching.
        search.set_field(SearchField::Author);
        *search.value_mut() = "a, b".into();
        assert_eq!(search.active_prefix(), "a, b");
    }
}

// ── search execution and autocomplete (Mode::Search) ────────────────────────

use crate::app::App;
use crate::app::models::Mode;
use crate::git;
use chrono::NaiveDate;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// Can this digit prefix still become a valid date? Month must be 01-12,
/// day starts 0-3, and a complete date must actually exist (no Feb 30).
fn date_digits_plausible(digits: &str) -> bool {
    let digits: Vec<u32> = digits.chars().filter_map(|c| c.to_digit(10)).collect();
    let n = digits.len();
    if n > 8 {
        return false;
    }
    if n >= 5 && digits[4] > 1 {
        return false; // month first digit 0 or 1
    }
    if n >= 6 {
        let month = digits[4] * 10 + digits[5];
        if month == 0 || month > 12 {
            return false;
        }
    }
    if n >= 7 && digits[6] > 3 {
        return false; // day first digit 0-3
    }
    if n == 8 {
        let text = format!(
            "{}{}{}{}-{}{}-{}{}",
            digits[0], digits[1], digits[2], digits[3], digits[4], digits[5], digits[6], digits[7]
        );
        return NaiveDate::parse_from_str(&text, "%Y-%m-%d").is_ok();
    }
    true
}

/// Input mask for the date fields: digits only, dashes inserted after YYYY
/// and MM automatically, capped at 8 digits (YYYY-MM-DD).
fn format_date_digits(digits: &str) -> String {
    let digits: String = digits
        .chars()
        .filter(char::is_ascii_digit)
        .take(8)
        .collect();
    let mut out = String::with_capacity(10);
    for (i, ch) in digits.chars().enumerate() {
        if i == 4 || i == 6 {
            out.push('-');
        }
        out.push(ch);
    }
    out
}

/// An empty input is no bound (`Ok(None)`); anything else must be a real
/// YYYY-MM-DD date, or the Err carries the hint for the popup.
fn validate_date(input: &str) -> Result<Option<String>, String> {
    let value = input.trim();
    if value.is_empty() {
        return Ok(None);
    }
    if NaiveDate::parse_from_str(value, "%Y-%m-%d").is_err() {
        return Err(format!("Invalid date '{value}', use YYYY-MM-DD."));
    }
    Ok(Some(value.to_string()))
}

/// From this many commits on, a file search over the whole list runs
/// beside the UI. git needs about 6 ms per 1,000 commits for one file:
/// below this the wait is too short to see.
pub(crate) const FILE_SEARCH_BACKGROUND_FROM: usize = 20_000;

/// From this many commits on, the popup says that a file search takes
/// time: a second and more for one file, far longer for a glob.
const FILE_SEARCH_CAUTION_FROM: usize = 200_000;

/// From this many commits to look at on, a code search runs beside the
/// UI: 8 processes need about 0.1 s for 1,000 commits of a large
/// repository.
const CODE_SEARCH_BACKGROUND_FROM: usize = 2_000;

/// The git behind a [`FileSearchJob`].
enum RunningSearch {
    /// One `git log` with the files of the search, and its text if any.
    File(git::FileSearch),
    /// Several, for a text without a file.
    Code(git::CodeSearch),
}

impl RunningSearch {
    /// What has come since the last call, and how it ended once it did.
    fn take(&mut self) -> (Vec<String>, Option<git::Result<()>>) {
        match self {
            Self::File(search) => search.take(),
            Self::Code(search) => search.take(),
        }
    }
}

/// A search over the whole list that git is working on: for a file, for
/// code, or for both. The list
/// stays free meanwhile; the result is taken in by
/// [`App::maybe_finish_file_search`].
pub struct FileSearchJob {
    search: RunningSearch,
    /// When git was started: the status line counts from here.
    pub started: std::time::Instant,
    /// Every hash git has printed so far.
    hashes: HashSet<String>,
    /// Those of them the list has not been told about yet: kept while
    /// nothing can be shown (another view or a popup is open).
    fresh: Vec<String>,
    /// git is done: how it ended, and after how long.
    ended: Option<(git::Result<()>, std::time::Duration)>,
    /// The list shows this search: its first hashes were taken in.
    shown: bool,
    query: SearchQuery,
    /// The inputs the search was started with. The result is theirs: it
    /// is dropped when the list has other inputs by then.
    values: Inputs,
    file_action: FileAction,
    file_full_history: bool,
    branch_hashes: Option<HashSet<String>>,
    tag_hashes: Option<HashSet<String>>,
    /// Started by the session restore: the filter and the `n`/`N`
    /// position to put back. The selection is then left where it is.
    restore: Option<(bool, usize)>,
    /// Started by the `:` bar: the commit that was selected then. The
    /// first matches known stand on the one nearest to it.
    pub(crate) near: Option<usize>,
}

impl FileSearchJob {
    /// git has ended; what it found last waits for the commit list.
    pub fn is_done(&self) -> bool {
        self.ended.is_some()
    }

    /// What is searched for, to start a message with.
    pub fn kind(&self) -> &'static str {
        match self.query.code {
            Some(_) => "Code search",
            None => "File search",
        }
    }

    /// Commits looked at, and of how many; `None` while git does not
    /// say (one `git log` walks the history for a file).
    pub fn progress(&self) -> Option<(usize, usize)> {
        match &self.search {
            RunningSearch::Code(search) => Some(search.progress()),
            RunningSearch::File(_) => None,
        }
    }

    /// For tests: git is taken out of the search, which then never ends
    /// by itself; what git "finds" is said with `found`.
    #[cfg(test)]
    pub(crate) fn hold(&mut self, repo_path: &std::path::Path) {
        self.search = RunningSearch::File(git::FileSearch::waiting(repo_path).unwrap());
        self.hashes.clear();
        self.fresh.clear();
        self.ended = None;
    }

    /// For tests: git has printed these hashes.
    #[cfg(test)]
    pub(crate) fn found(&mut self, hashes: &[String]) {
        for hash in hashes {
            if self.hashes.insert(hash.clone()) {
                self.fresh.push(hash.clone());
            }
        }
    }
}

/// How many ranked suggestions to fetch — enough for a few "..." pages.
const SUGGESTION_FETCH: usize = 30;

// ── App impl: opening, suggestions ────────────────

impl App {
    /// `/`: open the search popup on the Quick field with the inputs of the
    /// last search still in place. The list of repository files (for File
    /// suggestions) is read on the first opening.
    pub(crate) fn open_search(&mut self) {
        // Opens during progressive loading too — inputs can be typed while
        // history streams in; execute_search tells the user if it's too early.
        self.search.set_field(SearchField::Quick);
        self.search.button_focus = None;
        self.search.notice = None;
        self.search.open_backup = Some(self.search.values.clone());
        // In a merge view the search is about that view; suggestions
        // ranked for the whole list before are not its suggestions.
        self.search.scope = self.search_scope();
        self.search.suggestion_cache = None;
        if self.search_file_candidates.is_empty()
            && let Ok(files) = git::list_repo_files(&self.repo_path)
        {
            self.search_file_candidates = files;
        }
        self.nav.push(Mode::Search);
    }

    /// What a search looks at: inside a merge view, the merge and the
    /// commits it brought in — what the view is built from, so a branch
    /// collapsed inside it counts. `None` outside one: every commit.
    pub(crate) fn search_scope(&mut self) -> Option<(String, Vec<usize>)> {
        let merge = self.drill_stack.last()?.merge_hash.clone();
        let mut indices: Vec<usize> = self.drill_scope_depths(&merge).into_keys().collect();
        indices.extend(self.commit_position(&merge));
        indices.sort_unstable();
        indices.dedup();
        Some((merge, indices))
    }

    /// Fuzzy-ranked suggestions for the active field, with matched char
    /// positions for highlighting. Branch/Tag/File rank over their small
    /// candidate lists; Hash/Message/Author scan the whole commit list in
    /// parallel chunks, gated on a minimum query length and cached per
    /// (field, query, list length).
    pub(crate) fn search_suggestions(&mut self) -> Vec<(String, Vec<usize>)> {
        let field = self.search.field;
        let mut query = self.search.active_prefix().trim().to_string();
        // A leading `/` pins a file pattern to the top; the paths to
        // choose from do not start with one.
        if field == SearchField::File && query.starts_with('/') {
            query.remove(0);
        }
        // Scanning every commit for one typed letter is wasted work: the
        // commit-derived fields wait for a few chars.
        let min_query = match field {
            SearchField::Hash => 3,
            SearchField::Message | SearchField::Quick => 2,
            SearchField::Author => 0,
            SearchField::File | SearchField::Branch | SearchField::Tag => 0,
            SearchField::DateFrom | SearchField::DateTo | SearchField::Code => return Vec::new(),
        };
        if query.chars().count() < min_query {
            return Vec::new();
        }
        if let Some((f, q, len, cached)) = &self.search.suggestion_cache
            && *f == field
            && *q == query
            && *len == self.commits.len()
        {
            return cached.clone();
        }
        let results = match field {
            SearchField::File => fuzzy_rank(
                self.search_file_candidates.iter().map(String::as_str),
                &query,
                SUGGESTION_FETCH,
            ),
            SearchField::Branch | SearchField::Tag => {
                let names = self.ref_names_for_field(field);
                fuzzy_rank(names.iter().map(String::as_str), &query, SUGGESTION_FETCH)
            }
            // Hashes: substring matches only — scattered hex is meaningless.
            SearchField::Hash => self.fuzzy_rank_commits(|c| c.hash.as_str(), &query, true),
            // Quick's suggestion corpus: commit messages (its dominant use).
            SearchField::Message | SearchField::Quick => {
                self.fuzzy_rank_commits(|c| c.message.as_str(), &query, false)
            }
            SearchField::Author => {
                self.fuzzy_rank_commits(|c| c.author_name.as_str(), &query, false)
            }
            SearchField::DateFrom | SearchField::DateTo | SearchField::Code => Vec::new(),
        };
        self.search.suggestion_page_start = 0;
        self.search.suggestion_cache = Some((field, query, self.commits.len(), results.clone()));
        results
    }

    /// Chunked-parallel fuzzy ranking over a per-commit string field; the
    /// per-chunk top lists (`SUGGESTION_FETCH` each) are merged, deduped
    /// (messages and authors repeat)
    /// and re-ranked.
    fn fuzzy_rank_commits<F>(
        &self,
        extract: F,
        query: &str,
        substring_only: bool,
    ) -> Vec<(String, Vec<usize>)>
    where
        F: Fn(&git::CommitInfo) -> &str + Sync,
    {
        // A merge view: its commits only, few enough for one pass.
        if let Some((_, indices)) = &self.search.scope {
            let texts = indices
                .iter()
                .filter_map(|&idx| self.commits.get(idx))
                .map(&extract);
            let mut seen = HashSet::new();
            return fuzzy_rank_scored(texts, query, usize::MAX, substring_only)
                .into_iter()
                .filter(|(_, candidate, _)| seen.insert(candidate.clone()))
                .take(SUGGESTION_FETCH)
                .map(|(_, candidate, positions)| (candidate, positions))
                .collect();
        }
        // Whole list: one chunk per worker, each returns its own top candidates.
        let workers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(1, 8);
        let chunk_size = self.commits.len().div_ceil(workers).max(1);
        let per_chunk: Vec<Vec<(i64, String, Vec<usize>)>> = std::thread::scope(|scope| {
            let extract = &extract;
            let handles: Vec<_> = self
                .commits
                .chunks(chunk_size)
                .map(|chunk| {
                    scope.spawn(move || {
                        fuzzy_rank_scored(
                            chunk.iter().map(extract),
                            query,
                            SUGGESTION_FETCH,
                            substring_only,
                        )
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().expect("suggestion worker panicked"))
                .collect()
        });
        let mut merged: Vec<(i64, String, Vec<usize>)> = per_chunk.into_iter().flatten().collect();
        merged.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let mut seen = HashSet::new();
        merged
            .into_iter()
            .filter(|(_, candidate, _)| seen.insert(candidate.clone()))
            .take(SUGGESTION_FETCH)
            .map(|(_, candidate, positions)| (candidate, positions))
            .collect()
    }

    /// Hashes of the commits that the matching branches and tags point at —
    /// not every commit reachable from them: a tag near HEAD would then match
    /// the whole history. So n/N hop from ref to ref, and `z` leaves the
    /// labeled commits.
    fn ref_target_hashes(
        &self,
        values: &Inputs,
        field: SearchField,
    ) -> Result<Option<HashSet<String>>, String> {
        let query = values[field.index()].trim();
        if query.is_empty() {
            return Ok(None);
        }
        let want_tag = field == SearchField::Tag;
        let parts: Vec<&str> = query
            .split(" OR ")
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect();
        let targets: Vec<String> = self
            .ref_labels
            .iter()
            .filter(|(_, labels)| {
                labels.iter().any(|label| {
                    (label.kind == git::RefKind::Tag) == want_tag
                        && parts
                            .iter()
                            .any(|part| wildcard_or_contains(&label.name, part))
                })
            })
            .map(|(hash, _)| hash.clone())
            .collect();
        if targets.is_empty() {
            return Err(format!(
                "No {} matches '{query}'.",
                field.label().to_lowercase()
            ));
        }
        // The walk is HEAD-only, so an unmerged branch (or a remote ahead of
        // local) points at a commit that is NOT in the loaded list. Resolve
        // such refs to their nearest ancestor that IS loaded — the branch
        // point — instead of silently matching nothing.
        let mut hashes: HashSet<String> = HashSet::new();
        let mut missing: Vec<String> = Vec::new();
        for hash in targets {
            if self.commit_index.contains_key(&hash) {
                hashes.insert(hash);
            } else {
                missing.push(hash);
            }
        }
        if !missing.is_empty()
            && let Ok(repo) = git2::Repository::discover(&self.repo_path)
        {
            // Limits, so a search never hangs on a huge repository: at most this
            // many refs are walked, each at most this many commits deep.
            const MAX_REFS: usize = 20;
            const MAX_WALK: usize = 100_000;
            for tip in missing.into_iter().take(MAX_REFS) {
                let Ok(oid) = git2::Oid::from_str(&tip) else {
                    continue;
                };
                let mut stack = vec![oid];
                let mut seen: HashSet<git2::Oid> = HashSet::new();
                let mut steps = 0usize;
                while let Some(oid) = stack.pop() {
                    if !seen.insert(oid) {
                        continue;
                    }
                    steps += 1;
                    if steps > MAX_WALK {
                        break;
                    }
                    let hex = oid.to_string();
                    if self.commit_index.contains_key(&hex) {
                        hashes.insert(hex);
                        break;
                    }
                    if let Ok(commit) = repo.find_commit(oid) {
                        stack.extend(commit.parent_ids());
                    }
                }
            }
        }
        if hashes.is_empty() {
            return Err(format!(
                "'{query}' matches refs, but none of their commits are in the loaded history."
            ));
        }
        Ok(Some(hashes))
    }

    /// Sorted, deduped ref names for the Branch (local + remote) or Tag field.
    fn ref_names_for_field(&self, field: SearchField) -> Vec<String> {
        let want_tag = field == SearchField::Tag;
        let mut names: Vec<String> = self
            .ref_labels
            .values()
            .flatten()
            .filter(|label| (label.kind == git::RefKind::Tag) == want_tag)
            .map(|label| label.name.clone())
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// Apply the first candidate that differs from the current input.
    /// Returns `false` when there was nothing to complete.
    pub(crate) fn autocomplete_search(&mut self) -> bool {
        // Nothing typed in the active segment: Tab means "next input", not
        // "take the first suggestion" (Author/File/Branch/Tag list
        // suggestions even for an empty query).
        if self.search.active_prefix().trim().is_empty() {
            return false;
        }
        let candidates: Vec<String> = self
            .search_suggestions()
            .into_iter()
            .map(|(candidate, _)| candidate)
            .collect();
        let current = self.search.active_prefix().to_lowercase();
        if let Some(candidate) = candidates
            .into_iter()
            .find(|candidate| candidate.to_lowercase() != current)
        {
            self.apply_completion(&candidate);
            true
        } else {
            false
        }
    }

    /// Put a chosen suggestion into the active field (Tab or a click on the
    /// Suggestions line). File keeps the segments before the last comma,
    /// completing only the tail; other fields are replaced whole.
    pub(crate) fn apply_completion(&mut self, candidate: &str) {
        let value = self.search.value(self.search.field);
        // Last separator wins; File also treats commas as separators.
        let mut cut: Option<usize> = SearchState::multi_value_separator(self.search.field)
            .and_then(|sep| value.rfind(sep).map(|pos| pos + sep.len()));
        if self.search.field == SearchField::File
            && let Some(comma) = value.rfind(',')
        {
            cut = Some(cut.map_or(comma + 1, |c| c.max(comma + 1)));
        }
        let kept = cut.map(|c| &value[..c]).unwrap_or("");
        // A whole path from the top: with its `/` git looks at that path
        // only, which is the fast search.
        let rooted;
        let candidate = if self.search.field == SearchField::File {
            rooted = format!("/{candidate}");
            rooted.as_str()
        } else {
            candidate
        };
        let completed = if kept.is_empty() {
            candidate.to_string()
        } else if kept.ends_with(',') {
            format!("{kept} {candidate}")
        } else {
            format!("{kept}{candidate}") // " OR " already carries spacing
        };
        *self.search.value_mut() = completed;
        self.search.cursor = self.search.value(self.search.field).chars().count();
        self.search.reset_backup = None;
    }

    /// --stats metric name for the file-search git call: full/fast history
    /// crossed with the action filter (static strings for push_perf_metric).
    fn file_search_metric(full_history: bool, action: FileAction) -> &'static str {
        use FileAction as A;
        match (full_history, action) {
            (true, A::All) => "search.files full+All",
            (true, A::Added) => "search.files full+Added",
            (true, A::Modified) => "search.files full+Modified",
            (true, A::Deleted) => "search.files full+Deleted",
            (true, A::Renamed) => "search.files full+Renamed",
            (false, A::All) => "search.files fast+All",
            (false, A::Added) => "search.files fast+Added",
            (false, A::Modified) => "search.files fast+Modified",
            (false, A::Deleted) => "search.files fast+Deleted",
            (false, A::Renamed) => "search.files fast+Renamed",
        }
    }

    // ── App impl: running a search, results in the list ────────────────

    /// Run the search of the popup inputs (Enter / the Search button). On a
    /// problem — history still loading, bad input, git error, no ref found —
    /// the popup stays open with a notice and the previous results are kept.
    /// Otherwise the old results are replaced; with matches the popup closes
    /// and the first match is selected, without matches it stays open.
    pub(crate) fn execute_search(&mut self) {
        self.execute_search_as(None);
    }

    /// [`Self::execute_search`]; with `restore` (the filter and the
    /// `n`/`N` position of a saved session) for a file search that runs
    /// beside the UI.
    pub(crate) fn execute_search_as(&mut self, restore: Option<(bool, usize)>) {
        if self.history_loading {
            self.search.notice = Some(format!(
                "History still loading ({} commits so far) — try again in a moment.",
                self.commits.len()
            ));
            return;
        }
        let query = match SearchQuery::parse(&self.search.values) {
            Ok(query) => query,
            Err(err) => {
                self.search.notice = Some(err);
                return;
            }
        };
        self.search.notice = None;
        // A merge view on screen: the search is about its commits, and
        // git walks only what the merge brought in, not every branch.
        self.search.scope = self.search_scope();
        let scope = self.search.scope.clone();
        let range = scope.as_ref().map(|(merge, _)| format!("{merge}^1..{merge}"));

        // Hash sets that need the repo: branch/tag refs + file pathspec log.
        let search_started = std::time::Instant::now();
        let values = self.search.values.clone();
        let branch_hashes = match self.ref_target_hashes(&values, SearchField::Branch) {
            Ok(hashes) => hashes,
            Err(err) => {
                self.search.notice = Some(err);
                return;
            }
        };
        let tag_hashes = match self.ref_target_hashes(&values, SearchField::Tag) {
            Ok(hashes) => hashes,
            Err(err) => {
                self.search.notice = Some(err);
                return;
            }
        };
        // A new search takes the place of one git is still working on.
        self.file_search_job = None;
        // Every branch of a large repository: git works beside the UI.
        if !query.file_patterns.is_empty()
            && scope.is_none()
            && self.commits.len() >= self.file_search_background_from
        {
            self.start_file_search(query, None, branch_hashes, tag_hashes, restore);
            return;
        }
        let mut git_elapsed = None;
        let git_hashes = if query.file_patterns.is_empty() {
            match &query.code {
                None => None,
                Some(text) => {
                    // The other fields cost nothing: git looks only at the
                    // commits they leave, and never at a merge.
                    let fits = |commit: &git::CommitInfo| {
                        !commit.is_merge
                            && query.matches(commit, None, branch_hashes.as_ref(), tag_hashes.as_ref())
                    };
                    let commits: Vec<git2::Oid> = match &scope {
                        Some((_, indices)) => indices
                            .iter()
                            .filter_map(|&idx| self.commits.get(idx))
                            .filter(|commit| fits(commit))
                            .filter_map(|commit| git2::Oid::from_str(&commit.hash).ok())
                            .collect(),
                        None => parallel_filter_indices(&self.commits, fits)
                            .into_iter()
                            .filter_map(|idx| git2::Oid::from_str(&self.commits[idx].hash).ok())
                            .collect(),
                    };
                    let many = CODE_SEARCH_BACKGROUND_FROM.min(self.file_search_background_from);
                    let beside = scope.is_none() && (restore.is_some() || commits.len() >= many);
                    let git_started = std::time::Instant::now();
                    let search = git::CodeSearch::start(&self.repo_path, commits, text);
                    if beside {
                        self.start_file_search(query, Some(search), branch_hashes, tag_hashes, restore);
                        return;
                    }
                    match search.wait() {
                        Ok(hashes) => {
                            git_elapsed = Some(git_started.elapsed());
                            Some(hashes)
                        }
                        Err(err) => {
                            self.search.notice = Some(format!("Search error: {err}"));
                            return;
                        }
                    }
                }
            }
        } else {
            let patterns: Vec<&str> = query.file_patterns.iter().map(String::as_str).collect();
            let file_started = std::time::Instant::now();
            let file_search = |range: Option<&str>| {
                git::matching_commit_hashes_for_file(
                    &self.repo_path,
                    &patterns,
                    query.code.as_deref(),
                    self.search.file_full_history,
                    self.search.file_action.diff_filter(),
                    range,
                )
            };
            // A range git does not take (no first parent) is not an error
            // of the search: every branch is walked, the view still limits.
            match file_search(range.as_deref()).or_else(|err| match range {
                Some(_) => file_search(None),
                None => Err(err),
            }) {
                Ok(hashes) => {
                    git_elapsed = Some(file_started.elapsed());
                    Some(hashes)
                }
                Err(err) => {
                    self.search.notice = Some(format!("Search error: {err}"));
                    return;
                }
            }
        };

        // Everything that can fail is behind us: only now drop the old result.
        self.search.clear_matches();
        self.search.executed_terms = Some(query.executed_terms());
        let matches = |commit: &git::CommitInfo| {
            query.matches(
                commit,
                git_hashes.as_ref(),
                branch_hashes.as_ref(),
                tag_hashes.as_ref(),
            )
        };
        self.search.matches = match &scope {
            Some((_, indices)) => indices
                .iter()
                .copied()
                .filter(|&idx| self.commits.get(idx).is_some_and(&matches))
                .collect(),
            None => parallel_filter_indices(&self.commits, matches),
        };
        self.search.match_pos = 0;
        self.search.active_file_patterns = query.file_patterns.clone();
        // The A/M/D/R letters were computed for the previous file patterns.
        self.file_status_cache.clear();
        self.report_search_timing(search_started.elapsed(), git_elapsed);
    }

    // ── App impl: a file search beside the UI ────────────────

    /// Start git on the file patterns of `query` (`code_search`: the
    /// search of a text in no file, started already) and leave the popup: the
    /// list is free while git works, the status line says that it does.
    /// The result of the search before goes at once, with its filter,
    /// and the list stands on its first row: what is on screen is not
    /// taken for the answer. A search the session restore starts leaves
    /// the selection where it is.
    fn start_file_search(
        &mut self,
        query: SearchQuery,
        code_search: Option<git::CodeSearch>,
        branch_hashes: Option<HashSet<String>>,
        tag_hashes: Option<HashSet<String>>,
        restore: Option<(bool, usize)>,
    ) {
        let patterns: Vec<&str> = query.file_patterns.iter().map(String::as_str).collect();
        let search = match code_search {
            Some(search) => RunningSearch::Code(search),
            None => match git::FileSearch::start(
                &self.repo_path,
                &patterns,
                query.code.as_deref(),
                self.search.file_full_history,
                self.search.file_action.diff_filter(),
            ) {
                Ok(search) => RunningSearch::File(search),
                Err(err) => {
                    self.search.notice = Some(format!("Search error: {err}"));
                    return;
                }
            },
        };
        self.file_search_job = Some(FileSearchJob {
            search,
            started: std::time::Instant::now(),
            hashes: HashSet::new(),
            fresh: Vec::new(),
            ended: None,
            shown: false,
            query,
            values: self.search.values.clone(),
            file_action: self.search.file_action,
            file_full_history: self.search.file_full_history,
            branch_hashes,
            tag_hashes,
            restore,
            near: None,
        });
        self.status_message = None;
        if matches!(self.mode(), Mode::Search) {
            self.search.open_backup = None; // search accepted: keep the edits
            self.nav.pop();
        }
        if restore.is_none() {
            self.search.clear_matches();
            self.file_status_cache.clear();
            if std::mem::take(&mut self.search.filter_active) {
                self.rebuild_visible();
            }
            self.move_top();
            self.commit_diff_scroll = 0;
            self.commit_diff_info_scroll = 0;
            self.schedule_selected_stats_load();
        }
    }

    /// `Esc` in the commit list, `Z`: stop the search git is working
    /// on. False when there is none.
    pub(crate) fn stop_file_search(&mut self) -> bool {
        let Some(job) = self.file_search_job.take() else {
            return false;
        };
        // What was found until now stays in the list, said to be a part.
        let found = self.search.matches.len();
        self.search.partial = job.shown && found > 0;
        self.status_message = Some(match self.search.partial {
            true => format!(
                "{} stopped: {} matches so far.",
                job.kind(),
                crate::app::state::grouped(found)
            ),
            false => format!("{} stopped.", job.kind()),
        });
        true
    }

    /// Once per main loop turn: take in what the file search has found.
    /// git prints the hashes while it walks, newest commit first: the
    /// list goes to the first match as soon as there is one, the matches
    /// that follow are added where they belong and the cursor is left
    /// alone. Shown only in the commit list with nothing over it: a
    /// result that moves the selection must not arrive under a confirm
    /// or in the middle of a squash. While the history loads there is no
    /// list to match against.
    pub(crate) fn maybe_finish_file_search(&mut self) {
        let Some(mut job) = self.file_search_job.take() else {
            return;
        };
        if job.ended.is_none() {
            let (found, ended) = job.search.take();
            for hash in found {
                if job.hashes.insert(hash.clone()) {
                    job.fresh.push(hash);
                }
            }
            job.ended = ended.map(|result| (result, job.started.elapsed()));
        }
        let done = job.is_done();
        if self.history_loading
            || !matches!(self.mode(), Mode::Normal)
            || (!done && job.fresh.is_empty())
        {
            self.file_search_job = Some(job);
            return;
        }
        // The list outside a merge view, and a search the session restore
        // started (it has a filter and a position to put back), get the
        // whole result at once.
        if !self.drill_stack.is_empty() || job.restore.is_some() {
            match done {
                true => self.finish_whole_file_search(job),
                false => self.file_search_job = Some(job),
            }
            return;
        }
        if self.search.values != job.values
            || self.search.file_action != job.file_action
            || self.search.file_full_history != job.file_full_history
        {
            return; // other inputs by now: git is stopped with the job
        }
        if !std::mem::replace(&mut job.shown, true) {
            self.search.clear_matches();
            self.search.scope = None;
            self.search.executed_terms = Some(job.query.executed_terms());
            self.search.active_file_patterns = job.query.file_patterns.clone();
            // The A/M/D/R letters were computed for the previous file patterns.
            self.file_status_cache.clear();
        }
        // The other fields of the search, for the commits git names.
        let fresh = std::mem::take(&mut job.fresh);
        let added: Vec<usize> = (fresh.iter())
            .filter_map(|hash| self.commit_position(hash))
            .filter(|&idx| {
                job.query.matches(
                    &self.commits[idx],
                    Some(&job.hashes),
                    job.branch_hashes.as_ref(),
                    job.tag_hashes.as_ref(),
                )
            })
            .collect();
        if !added.is_empty() {
            let first = self.search.matches.is_empty();
            // The match `n`/`N` stand on keeps its number's commit.
            let on = self.search.matches.get(self.search.match_pos).copied();
            self.search.matches.extend(added);
            self.search.matches.sort_unstable();
            self.search.matches.dedup();
            if first {
                let commit_idx = self.search.stand_near(job.near).unwrap_or(self.search.matches[0]);
                self.select_commit_idx(commit_idx);
                self.commit_diff_scroll = 0;
                self.commit_diff_info_scroll = 0;
                self.schedule_selected_stats_load();
            } else if let Some(on) = on {
                self.search.match_pos = self.search.matches.binary_search(&on).unwrap_or(0);
            }
        }
        let Some((result, took)) = job.ended.take() else {
            self.file_search_job = Some(job);
            return;
        };
        let found = self.search.matches.len();
        let timing = self.search_timing(took, Some(took));
        self.status_message = Some(match (result, found) {
            (Err(err), 0) => format!("{} error: {err}", job.kind()),
            (Err(err), _) => {
                self.search.partial = true;
                format!("{} error: {err} {found} matches were found before it.", job.kind())
            }
            // No popup to say it in: it was left when git started.
            (Ok(()), 0) => format!("No matches in {timing}. /: change the search."),
            (Ok(()), _) => format!("Search: {found} matches in {timing}"),
        });
    }

    /// The whole result of a file search, taken in when git is done: for
    /// the list outside a merge view and for a search of the session
    /// restore.
    fn finish_whole_file_search(&mut self, mut job: FileSearchJob) {
        let Some((result, took)) = job.ended.take() else {
            return;
        };
        if let Err(err) = result {
            self.status_message = Some(format!("{} error: {err}", job.kind()));
            return;
        }
        let file_hashes = std::mem::take(&mut job.hashes);
        let started = std::time::Instant::now();
        let query = &job.query;
        let matches = parallel_filter_indices(&self.commits, |commit: &git::CommitInfo| {
            query.matches(
                commit,
                Some(&file_hashes),
                job.branch_hashes.as_ref(),
                job.tag_hashes.as_ref(),
            )
        });
        let found = matches.len();
        let same_inputs = |values: &Inputs, action: FileAction, full: bool| {
            *values == job.values && action == job.file_action && full == job.file_full_history
        };
        // A merge view is open: the search is the one of the list outside
        // all views, which the first frame keeps.
        if let Some(frame) = self.drill_stack.first_mut() {
            let outer = &mut frame.outer_search;
            if !same_inputs(&outer.values, outer.file_action, outer.file_full_history) {
                return;
            }
            outer.match_pos = job.restore.map_or(0, |(_, pos)| pos.min(found.saturating_sub(1)));
            outer.filter_active = found > 0 && job.restore.is_some_and(|(filter, _)| filter);
            outer.executed_terms = (found > 0).then(|| query.executed_terms());
            outer.active_file_patterns = match found {
                0 => Vec::new(),
                _ => query.file_patterns.clone(),
            };
            outer.matches = matches;
            self.status_message = Some(format!(
                "{} done: {} matches in the list outside this merge view.",
                job.kind(),
                crate::app::state::grouped(found)
            ));
            return;
        }
        if !same_inputs(&self.search.values, self.search.file_action, self.search.file_full_history) {
            return;
        }
        self.search.clear_matches();
        self.search.scope = None;
        self.search.executed_terms = Some(query.executed_terms());
        self.search.matches = matches;
        self.search.active_file_patterns = query.file_patterns.clone();
        // The A/M/D/R letters were computed for the previous file patterns.
        self.file_status_cache.clear();
        let timing = self.search_timing(took + started.elapsed(), Some(took));
        if found == 0 {
            // No popup to say it in: it was left when git started.
            self.status_message = Some(format!("No matches in {timing}. /: change the search."));
            if std::mem::take(&mut self.search.filter_active) {
                self.rebuild_visible();
            }
            return;
        }
        if self.search.filter_active {
            // A live filter follows the new result set.
            self.rebuild_visible();
        }
        match job.restore {
            Some((filter, match_pos)) => {
                if filter && !self.search.filter_active {
                    self.toggle_search_filter();
                }
                self.search.match_pos = match_pos.min(found - 1);
            }
            None => {
                let commit_idx = self.search.stand_near(job.near).unwrap_or(self.search.matches[0]);
                self.select_commit_idx(commit_idx);
                self.commit_diff_scroll = 0;
                self.commit_diff_info_scroll = 0;
                self.schedule_selected_stats_load();
            }
        }
        self.status_message = Some(format!("Search: {found} matches in {timing}"));
    }

    /// What the popup says about a search for a file or for code before it
    /// is run: on a large repository git reads the whole history for it.
    /// `None` when neither is asked for, in a merge view (git reads only what the
    /// merge brought in) and on a repository where the wait is short.
    pub(crate) fn file_search_caution(&self) -> Option<String> {
        let typed = |field| !self.search.value(field).trim().is_empty();
        let (file, code) = (typed(SearchField::File), typed(SearchField::Code));
        if !(file || code) || self.search.scope.is_some() || self.commits.len() < FILE_SEARCH_CAUTION_FROM {
            return None;
        }
        let commits = crate::app::state::grouped(self.commits.len());
        Some(match (file, code) {
            (false, true) => format!("Code in {commits} commits takes a while. Faster with a file."),
            (_, false) => format!("File search over {commits} commits takes time. Esc stops it."),
            (_, true) => format!("Code search over {commits} commits takes time. Esc stops it."),
        })
    }

    /// The timing of a search for the user: the metrics for `--stats`,
    /// and the text the messages end with.
    fn search_timing(
        &mut self,
        total_elapsed: std::time::Duration,
        git_elapsed: Option<std::time::Duration>,
    ) -> String {
        // Timing: total search + the git call, a file search split by
        // full/fast history and action filter (--stats picks these up; the
        // messages below let the user compare modes interactively).
        let code = !self.search.value(SearchField::Code).trim().is_empty();
        self.push_perf_metric("search.execute", total_elapsed);
        if let Some(elapsed) = git_elapsed {
            let metric = match code {
                true => "search.code",
                false => Self::file_search_metric(self.search.file_full_history, self.search.file_action),
            };
            self.push_perf_metric(metric, elapsed);
        }
        let (total_elapsed, git_elapsed) = (
            crate::app::state::shown(total_elapsed),
            git_elapsed.map(crate::app::state::shown),
        );
        match git_elapsed {
            Some(elapsed) if code => {
                format!("{} ms (code {} ms)", total_elapsed.as_millis(), elapsed.as_millis())
            }
            Some(elapsed) => format!(
                "{} ms (files {} ms, {} history, action {:?})",
                total_elapsed.as_millis(),
                elapsed.as_millis(),
                if self.search.file_full_history {
                    "full"
                } else {
                    "fast"
                },
                self.search.file_action,
            ),
            None => format!("{} ms", total_elapsed.as_millis()),
        }
    }

    /// Timing metrics + user-facing result messages, then close-or-stay.
    fn report_search_timing(
        &mut self,
        total_elapsed: std::time::Duration,
        git_elapsed: Option<std::time::Duration>,
    ) {
        let timing_suffix = self.search_timing(total_elapsed, git_elapsed);
        if self.search.matches.is_empty() {
            // Stay in the popup so the inputs can be adjusted; the status
            // line is hidden behind it, so tell the user right here.
            self.search.notice = Some(match &self.search.scope {
                Some((_, indices)) => format!(
                    "No matches in this merge view ({} commits, {timing_suffix}). Esc, then Backspace: search the whole repository.",
                    indices.len()
                ),
                None => format!("No matches in {timing_suffix}. Adjust the search or Esc to close."),
            });
            if self.search.filter_active {
                self.search.filter_active = false;
                self.rebuild_visible();
            }
            return;
        }
        tracing::debug!(
            "search: {} matches in {timing_suffix}",
            self.search.matches.len()
        );
        self.status_message = Some(format!(
            "Search{}: {} matches in {timing_suffix}",
            if self.search.scope.is_some() {
                " (this merge view only)"
            } else {
                ""
            },
            self.search.matches.len()
        ));
        self.search.open_backup = None; // search accepted: keep the edits
        // The `:` bar runs a search with no popup to leave.
        if matches!(self.mode(), Mode::Search) {
            self.nav.pop();
        }
        if self.search.filter_active {
            // A live filter follows the new result set.
            self.rebuild_visible();
        }
        if let Some(&commit_idx) = self.search.matches.first() {
            self.select_commit_idx(commit_idx);
            self.commit_diff_scroll = 0;
            self.commit_diff_info_scroll = 0;
            self.schedule_selected_stats_load();
            // Match info in the status line is DERIVED from search state at
            // render time (status_line_content); the timing message set
            // above is a one-shot transient, which is what status_message
            // is for.
        }
    }

    /// A merge view was entered, its frame is on the stack: the search
    /// of the list outside is put aside in that frame. The view starts
    /// with the same inputs and with those of its matches that are
    /// commits of the view — same highlight, `n`/`N` among them, no
    /// filter — so a merge found by a search opens with what was
    /// searched for marked. Call before the rows are rebuilt.
    pub(crate) fn search_enters_view(&mut self) {
        let outer = self.search.take_result();
        if !outer.matches.is_empty() {
            let inside = self.search_scope().map(|(_, indices)| indices).unwrap_or_default();
            self.search.matches = (inside.into_iter())
                .filter(|idx| outer.matches.binary_search(idx).is_ok())
                .collect();
            if !self.search.matches.is_empty() {
                self.search.active_file_patterns.clone_from(&outer.active_file_patterns);
                self.search.executed_terms.clone_from(&outer.executed_terms);
            }
        }
        if let Some(frame) = self.drill_stack.last_mut() {
            frame.outer_search = outer;
        }
    }

    /// A merge view was left, `outer` is what its frame kept: the search
    /// of the list outside is back as it was — inputs, matches, `n`/`N`
    /// position, filter. What was typed and found inside the view goes
    /// with the view. Call before the rows are rebuilt.
    pub(crate) fn search_leaves_view(&mut self, outer: SearchResult) {
        // The A/M/D/R letters are those of the file patterns of a result.
        if self.search.active_file_patterns != outer.active_file_patterns {
            self.file_status_cache.clear();
        }
        self.search.put_result(outer);
    }

    /// The `z` filter is on and has matches to show: rows that are no
    /// match are hidden. The one question every reader of the filter asks.
    pub(crate) fn filter_applies(&self) -> bool {
        self.search.filter_active && !self.search.matches.is_empty()
    }

    /// Clear the whole search from the list (key: Z): matches, filter, done.
    /// Popup inputs stay put — Undo Reset in the popup brings them back.
    /// The list has the result of a search: matches, or the `z` filter.
    pub(crate) fn search_kept(&self) -> bool {
        !self.search.matches.is_empty() || self.search.filter_active
    }

    pub(crate) fn clear_search_results(&mut self) {
        self.file_search_job = None;
        let had_anything = !self.search.matches.is_empty() || self.search.filter_active;
        self.search.clear_matches();
        if self.search.filter_active {
            self.search.filter_active = false;
            self.rebuild_visible();
        }
        self.status_message = Some(if had_anything {
            "Search cleared.".into()
        } else {
            "No active search.".into()
        });
    }

    /// Toggle showing only search matches in the commit list (key: z).
    pub(crate) fn toggle_search_filter(&mut self) {
        // A list that grows and reorders under the cursor is worse than
        // a wait: the filter is for a search that is done.
        if self.file_search_runs() {
            self.status_message =
                Some("z: when the search is done. Esc stops it and keeps what it found.".into());
            return;
        }
        if !self.search.filter_active && self.search.matches.is_empty() {
            self.status_message = Some("No search matches to filter. /: search first.".into());
            return;
        }
        let keep = self.selected_commit().map(|c| c.hash.clone());
        self.search.filter_active = !self.search.filter_active;
        self.rebuild_visible();
        let keep_idx = keep.as_deref().and_then(|h| self.commit_position(h));
        if self.search.filter_active {
            let target = keep_idx
                .filter(|idx| self.search.matches.binary_search(idx).is_ok())
                .or_else(|| self.search.matches.first().copied());
            if let Some(idx) = target {
                self.select_commit_idx(idx);
            }
            self.status_message = Some(format!(
                "Filter: showing {} matched commit{}. z: remove filter.",
                self.search.matches.len(),
                if self.search.matches.len() == 1 {
                    ""
                } else {
                    "s"
                }
            ));
        } else {
            if let Some(idx) = keep_idx {
                self.select_commit_idx(idx);
            }
            self.status_message = Some("Filter removed.".into());
        }
        self.schedule_selected_stats_load();
    }

    /// n / N: select the next (previous) match of this view. A match hidden
    /// by a collapse keeps the selection where it is.
    /// git still reads for a file search of this list.
    pub(crate) fn file_search_runs(&self) -> bool {
        self.file_search_job.as_ref().is_some_and(|job| !job.is_done())
    }

    pub(crate) fn move_search_match(&mut self, forward: bool) {
        // No wrap around while more matches may come: the last one known
        // is not the last one, and the first may get one in front of it.
        let last = self.search.matches.len().saturating_sub(1);
        let at_end = if forward { self.search.match_pos == last } else { self.search.match_pos == 0 };
        if self.file_search_runs() && !self.search.matches.is_empty() && at_end {
            self.status_message = Some(match forward {
                true => "Last match so far: git still reads. Esc stops it.".into(),
                false => "First match so far: git still reads. Esc stops it.".into(),
            });
            return;
        }
        let Some(commit_idx) = self.search.next_match(forward) else {
            self.status_message = Some("Search: no matches.".into());
            return;
        };
        self.select_commit_idx(commit_idx);
        self.commit_diff_scroll = 0;
        self.commit_diff_info_scroll = 0;
        self.schedule_selected_stats_load();
        self.status_message = None; // derived segment shows the live position
    }

    // ── App impl: popup editing, buttons, mouse ────────────────

    /// Insert pasted text at the cursor of the focused input; line breaks
    /// become spaces (an input is one line).
    pub(crate) fn paste_search_text(&mut self, text: &str) {
        // What is selected is replaced.
        let mut at = self.search.cursor;
        if crate::app::editor::line::cut_selection(self.search.value_mut(), &mut at, &mut self.input_anchor).is_some() {
            self.search.cursor = at;
        }
        let mut chars: Vec<char> = self.search.value(self.search.field).chars().collect();
        let insert: Vec<char> = text.replace('\n', " ").chars().collect();
        let cursor = self.search.cursor.min(chars.len());
        chars.splice(cursor..cursor, insert.iter().copied());
        self.search.cursor = cursor + insert.len();
        *self.search.value_mut() = chars.into_iter().collect();
        if !insert.is_empty() {
            self.search.reset_backup = None;
        }
    }

    /// Bottom slots: 4 buttons (Search, Cancel, Reset, Help), plus the
    /// full-history checkbox and the file action while the file field has text.
    pub(crate) fn search_button_count(&self) -> usize {
        if self.search.value(SearchField::File).trim().is_empty() {
            4
        } else {
            6
        }
    }

    /// The bottom slots in the order the focus walks them, which is the
    /// order they stand in the popup: the file action and the
    /// full-history checkbox (while the File field has text), then the
    /// four buttons.
    fn search_slot_order(&self) -> &'static [usize] {
        match self.search_button_count() {
            4 => &[0, 1, 2, 3],
            _ => &[5, 4, 0, 1, 2, 3],
        }
    }

    /// Move focus through the popup ring: the fields, then the bottom slots.
    fn search_focus_step(&mut self, forward: bool) {
        let fields = SearchField::ALL.len();
        let slots = self.search_slot_order();
        let ring = fields + slots.len();
        let pos = match self.search.button_focus {
            // A slot that is no longer shown counts as the first one.
            Some(button) => fields + slots.iter().position(|slot| *slot == button).unwrap_or(0),
            None => self.search.field.index(),
        };
        let next = if forward {
            (pos + 1) % ring
        } else {
            (pos + ring - 1) % ring
        };
        if next < fields {
            self.search.button_focus = None;
            self.search.set_field(SearchField::ALL[next]);
        } else {
            self.search.field_button = None;
            self.search.button_focus = Some(slots[next - fields]);
        }
    }

    /// Semantics of a click inside the search popup. The mouse handler
    /// resolves pixels first (hit target, char position, double-click) so
    /// this is deterministic and testable without a terminal.
    pub(crate) fn apply_search_popup_hit(
        &mut self,
        hit: crate::app::layout::SearchPopupHit,
        clicked_char_pos: Option<usize>,
        double_click: bool,
        popup_inner_width: u16,
    ) {
        use crate::app::layout::SearchPopupHit;
        self.search.notice = None;
        self.search.field_button = None;
        match hit {
            SearchPopupHit::Field(index) => {
                let field = SearchField::ALL[index];
                self.search.set_field(field);
                self.search.button_focus = None;
                if let Some(pos) = clicked_char_pos {
                    let chars: Vec<char> = self.search.value(field).chars().collect();
                    // A click INSIDE an " OR " joiner would split it ("O|R") —
                    // those clicks open the remove-block confirm instead.
                    let flags = or_separator_flags(&chars);
                    let inside_separator = pos > 0
                        && pos < chars.len()
                        && flags.get(pos).copied().unwrap_or(false)
                        && flags.get(pos - 1).copied().unwrap_or(false);
                    if inside_separator {
                        let parsed = OrSegments::parse(&chars);
                        if let Some(seg_idx) = parsed.segments.iter().position(|seg| {
                            seg.joiner
                                .as_ref()
                                .is_some_and(|j| pos > j.start && pos < j.end)
                        }) {
                            let text: String = chars[parsed.segments[seg_idx].text.clone()]
                                .iter()
                                .collect();
                            let mut preview = format!("OR {}", text.trim());
                            if preview.chars().count() > 40 {
                                preview = preview.chars().take(37).collect::<String>() + "...";
                            }
                            self.nav.push(Mode::Confirm(
                                crate::app::models::ConfirmAction::RemoveOrSegment {
                                    field_index: index,
                                    segment_index: seg_idx,
                                    preview,
                                },
                                true,
                            ));
                        }
                    } else {
                        self.search.cursor = pos.min(chars.len());
                    }
                }
                if double_click && !self.search.value(field).is_empty() {
                    self.search.select_all = true;
                }
            }
            SearchPopupHit::ClearField(index) => {
                let field = SearchField::ALL[index];
                self.search.button_focus = None;
                if field == SearchField::DateFrom {
                    // Date row [ clear ] is staged: To first, then From.
                    self.clear_date_row_staged();
                } else {
                    // Multi-value fields clear one OR segment per click,
                    // from the right; others clear whole.
                    self.clear_field_staged(field);
                }
            }
            SearchPopupHit::Button(button) => {
                self.search.button_focus = Some(button);
                self.activate_search_button(button);
            }
            SearchPopupHit::FullHistoryToggle => {
                self.search.file_full_history = !self.search.file_full_history;
            }
            SearchPopupHit::FileAction(i) => {
                self.search.file_action = FileAction::ALL[i];
            }
            SearchPopupHit::ValueScrollLeft(index) | SearchPopupHit::ValueScrollRight(index) => {
                let field = SearchField::ALL[index];
                // set_field RESETS the cursor to the end — calling it on the
                // already-focused field made every left-click page from the
                // end again (stuck one page back).
                if self.search.field != field {
                    self.search.set_field(field);
                }
                self.search.button_focus = None;
                self.search.select_all = false;
                // Page the cursor; the window follows it (derived). Repeated
                // clicks walk all the way to either end.
                let page = usize::from(popup_inner_width / 2).max(1);
                let len = self.search.value(field).chars().count();
                self.search.cursor = if matches!(hit, SearchPopupHit::ValueScrollLeft(_)) {
                    self.search.cursor.saturating_sub(page)
                } else {
                    (self.search.cursor + page).min(len)
                };
            }
            SearchPopupHit::OrAppend(index) => {
                self.append_or_separator(SearchField::ALL[index]);
            }
            SearchPopupHit::SuggestionsPrev => {
                if let Some((_, _, _, list)) = self.search.suggestion_cache.as_ref() {
                    let widths: Vec<u16> =
                        list.iter().map(|(c, _)| c.chars().count() as u16).collect();
                    self.search.suggestion_page_start = crate::app::layout::previous_page_start(
                        &widths,
                        popup_inner_width,
                        self.search.suggestion_page_start,
                    );
                }
            }
            SearchPopupHit::SuggestionsMore => {
                // Next page starts after the last shown candidate.
                let shown_through = self
                    .search
                    .suggestion_cache
                    .as_ref()
                    .map(|(_, _, _, list)| {
                        let widths: Vec<u16> =
                            list.iter().map(|(c, _)| c.chars().count() as u16).collect();
                        let (placed, _) = crate::app::layout::layout_suggestions(
                            &widths,
                            self.search.suggestion_page_start,
                            popup_inner_width,
                        );
                        placed.last().map(|p| p.index + 1).unwrap_or(0)
                    })
                    .unwrap_or(0);
                self.advance_suggestion_page(shown_through);
            }
            SearchPopupHit::Suggestion(index) => {
                let candidate = self
                    .search
                    .suggestion_cache
                    .as_ref()
                    .and_then(|(_, _, _, list)| list.get(index))
                    .map(|(candidate, _)| candidate.clone());
                if let Some(candidate) = candidate {
                    self.apply_completion(&candidate);
                }
            }
        }
    }

    /// Do what the bottom slot `button` does (see `SearchState::button_focus`
    /// for the numbering). Slot 2 is Reset, or Undo Reset right after one.
    pub(crate) fn activate_search_button(&mut self, button: usize) {
        match button {
            0 => self.execute_search(),
            1 => self.cancel_search(),
            // '?' types into the inputs, so Search mode blocks the help key
            // (can_open_help) — the [ Help ] button is the way in here.
            3 => self.open_help(),
            4 => self.search.file_full_history = !self.search.file_full_history,
            5 => self.search.file_action = self.search.file_action.next(),
            _ => {
                if let Some(values) = self.search.reset_backup.take() {
                    // Undo Reset: bring the previous inputs back. Baseline
                    // moves with it — Esc afterwards keeps the restored state.
                    self.search.values = values.clone();
                    self.search.cursor = 0;
                    self.search.open_backup = Some(values);
                } else {
                    // Reset: clear inputs, drop matches (n/N go dead) and any
                    // active filter.
                    self.search.reset_backup = Some(self.search.values.clone());
                    self.search.values = Default::default();
                    self.search.cursor = 0;
                    self.search.clear_matches();
                    if self.search.filter_active {
                        self.search.filter_active = false;
                        self.rebuild_visible();
                    }
                    self.search.notice =
                        Some("Inputs and results cleared. Undo Reset restores inputs.".into());
                    // Reset takes effect immediately: Esc afterwards keeps the
                    // cleared state instead of resurrecting the old inputs.
                    self.search.open_backup = Some(self.search.values.clone());
                }
            }
        }
    }

    /// Cancel the popup (Esc, Cancel button, click outside): edits made in
    /// this popup session are discarded — the inputs return to what they were
    /// when the popup opened. A successful Search keeps them instead.
    pub(crate) fn cancel_search(&mut self) {
        if let Some(values) = self.search.open_backup.take() {
            self.search.values = values;
            self.search.cursor = 0;
        }
        self.search.notice = None;
        self.search.button_focus = None;
        self.search.field_button = None;
        self.nav.pop();
    }

    /// "..." pager: advance the suggestions page, wrapping to the start.
    pub(crate) fn advance_suggestion_page(&mut self, shown_through: usize) {
        let total = self
            .search
            .suggestion_cache
            .as_ref()
            .map(|(_, _, _, list)| list.len())
            .unwrap_or(0);
        self.search.suggestion_page_start = if shown_through >= total {
            0
        } else {
            shown_through
        };
    }

    /// Confirmed removal of an OR segment (the common confirm dialog's yes).
    pub(crate) fn remove_or_segment_confirmed(&mut self, field_index: usize, segment_index: usize) {
        let field = SearchField::ALL[field_index];
        self.search.set_field(field);
        let value = self.search.value(field).to_string();
        let chars: Vec<char> = value.chars().collect();
        let updated = OrSegments::parse(&chars).remove_segment(&value, segment_index);
        *self.search.value_mut() = updated;
        self.search.cursor = self.search.value(field).chars().count();
        self.search.notice = None;
        self.search.select_all = false;
    }

    /// [OR] button on a multi-value row: appends `` OR `` and keeps the
    /// field focused so the next value can be typed/picked from suggestions.
    pub(crate) fn append_or_separator(&mut self, field: SearchField) {
        if SearchState::multi_value_separator(field).is_none() {
            return;
        }
        self.search.set_field(field);
        let value = self.search.value(field).trim_end().to_string();
        if !value.is_empty() && !value.ends_with(" OR") {
            *self.search.value_mut() = format!("{value} OR ");
        }
        self.search.cursor = self.search.value(field).chars().count();
        self.search.select_all = false;
    }

    /// After a deletion in a multi-value field: if the active OR block just
    /// became empty (and others exist), ask — via the common confirm dialog —
    /// whether to drop the block entirely (joiner included).
    fn maybe_confirm_empty_or_block(&mut self) {
        let field = self.search.field;
        if SearchState::multi_value_separator(field).is_none() {
            return;
        }
        let chars: Vec<char> = self.search.value(field).chars().collect();
        let parsed = OrSegments::parse(&chars);
        if parsed.segments.len() < 2 {
            return;
        }
        let c = self.search.cursor;
        let Some(idx) = parsed
            .segments
            .iter()
            .position(|seg| c >= seg.text.start && c <= seg.text.end)
        else {
            return;
        };
        if parsed.segments[idx].text.is_empty() {
            self.nav.push(Mode::Confirm(
                crate::app::models::ConfirmAction::RemoveOrSegment {
                    field_index: field.index(),
                    segment_index: idx,
                    preview: "this empty OR block".into(),
                },
                true,
            ));
        }
    }

    /// [ clear ] on a multi-value field clears from the RIGHT, one OR
    /// segment per click ("a OR b OR c" → "a OR b" → "a" → ""). Plain
    /// fields (and the keyboard chords) clear whole.
    pub(crate) fn clear_field_staged(&mut self, field: SearchField) {
        self.search.set_field(field);
        if SearchState::multi_value_separator(field).is_some() {
            let value = self.search.value(field).to_string();
            let chars: Vec<char> = value.chars().collect();
            let parsed = OrSegments::parse(&chars);
            if parsed.segments.len() > 1 {
                let last = parsed.segments.len() - 1;
                *self.search.value_mut() = parsed.remove_segment(&value, last);
                self.search.cursor = self.search.value(field).chars().count();
                self.search.notice = None;
                self.search.select_all = false;
                return;
            }
        }
        self.clear_active_search_field();
    }

    /// The date row's [ clear ] works in stages: first click clears To (if
    /// set), second click clears From — trimming the range from the near end.
    pub(crate) fn clear_date_row_staged(&mut self) {
        let target = if !self.search.value(SearchField::DateTo).is_empty() {
            SearchField::DateTo
        } else {
            SearchField::DateFrom
        };
        self.search.set_field(target);
        self.clear_active_search_field();
    }

    /// Clear the active field (Ctrl+U, Alt/Ctrl/Shift+Backspace, or the
    /// last stage of a [ clear ] click).
    pub(crate) fn clear_active_search_field(&mut self) {
        self.search.value_mut().clear();
        self.search.cursor = 0;
        self.search.reset_backup = None;
        self.search.notice = None;
    }

    // ── App impl: keys of the search popup ────────────────

    /// Keys of the search popup. Always returns false: nothing here quits.
    pub(crate) fn handle_search(&mut self, key: KeyEvent) -> bool {
        // Any edit invalidates the "no matches" notice.
        if !matches!(key.code, KeyCode::Enter) {
            self.search.notice = None;
        }
        // Focus on the bottom slots: keys move between slots or press one;
        // nothing is typed.
        if let Some(button) = self.search.button_focus {
            match key.code {
                KeyCode::Esc => {
                    self.cancel_search();
                }
                KeyCode::Enter => self.activate_search_button(button),
                KeyCode::Tab | KeyCode::Down => self.search_focus_step(true),
                KeyCode::BackTab | KeyCode::Up => self.search_focus_step(false),
                // The file action: the arrows change it. The checkbox
                // has nothing beside it. The buttons: the one beside.
                KeyCode::Left if button == 5 => {
                    self.search.file_action = self.search.file_action.previous();
                }
                KeyCode::Right if button == 5 => {
                    self.search.file_action = self.search.file_action.next();
                }
                KeyCode::Left if button < 4 => {
                    self.search.button_focus = Some(button.saturating_sub(1));
                }
                KeyCode::Right if button < 4 => {
                    self.search.button_focus = Some((button + 1).min(3));
                }
                KeyCode::Char(' ') => self.activate_search_button(button),
                _ => {}
            }
            return false;
        }
        // Focus on a button of the field: Enter and Space press it, the
        // arrows walk text ← [ OR ] ← → [ clear ]. Any other key is for
        // the field again (a letter is typed, ↑/↓/Tab move on, Esc closes).
        if let Some(button) = self.search.field_button.take() {
            let field = self.search.field;
            match (key.code, button) {
                (KeyCode::Enter | KeyCode::Char(' '), FieldButton::Or) => {
                    self.append_or_separator(field);
                    return false;
                }
                (KeyCode::Enter | KeyCode::Char(' '), FieldButton::Clear) => {
                    if matches!(field, SearchField::DateFrom | SearchField::DateTo) {
                        self.clear_date_row_staged();
                    } else {
                        self.clear_field_staged(field);
                    }
                    return false;
                }
                (KeyCode::Right, _) => {
                    self.search.field_button = Some(FieldButton::Clear);
                    return false;
                }
                (KeyCode::Left, FieldButton::Clear) if self.search.or_button_shown() => {
                    self.search.field_button = Some(FieldButton::Or);
                    return false;
                }
                // Back in the text, at its end.
                (KeyCode::Left, _) => return false,
                _ => {}
            }
        }
        // A part of the text selected (Shift with the arrows, a drag):
        // Ctrl+C copies it, Ctrl+X cuts it, Backspace / Delete remove it,
        // typing replaces it. The dates are typed through a mask and have
        // no selection. A whole field selected by a double click is copied
        // and cut the same way.
        if !matches!(self.search.field, SearchField::DateFrom | SearchField::DateTo) {
            use crate::app::editor::line::{LineEdit, copy_key, select_key};
            let mut cursor = self.search.cursor;
            if self.search.select_all {
                (self.input_anchor, cursor) = (Some(0), usize::MAX);
            }
            if let Some(taken) = copy_key(self.search.value_mut(), &mut cursor, &mut self.input_anchor, key) {
                if key.code == KeyCode::Char('x') && taken.is_some() {
                    self.search.select_all = false;
                    self.search.cursor = cursor;
                    self.search.reset_backup = None;
                } else if self.search.select_all {
                    self.input_anchor = None;
                }
                if let Some(text) = taken {
                    self.report_copy(&text, false);
                }
                return false;
            }
            if self.search.select_all {
                // The keys of a whole field selected are below.
                self.input_anchor = None;
            } else {
                let done = select_key(self.search.value_mut(), &mut cursor, &mut self.input_anchor, key);
                self.search.cursor = cursor;
                match done {
                    LineEdit::Unhandled => {}
                    LineEdit::Moved => return false,
                    LineEdit::Changed => {
                        self.search.reset_backup = None;
                        return false;
                    }
                }
            }
        }
        // Double-click selection: destructive keys clear, typing replaces,
        // navigation deselects. Esc/Enter keep their popup meaning.
        if self.search.select_all {
            match key.code {
                KeyCode::Backspace | KeyCode::Delete => {
                    self.search.select_all = false;
                    self.clear_active_search_field();
                    return false;
                }
                KeyCode::Char(ch)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    self.search.select_all = false;
                    *self.search.value_mut() = ch.to_string();
                    self.search.cursor = 1;
                    self.search.reset_backup = None;
                    return false;
                }
                KeyCode::Esc | KeyCode::Enter => {}
                _ => self.search.select_all = false,
            }
        }
        match key.code {
            KeyCode::Esc => {
                self.cancel_search();
            }
            KeyCode::Enter => self.execute_search(),
            KeyCode::Tab => {
                // Tab completes when the field has suggestions, otherwise it
                // moves to the next field (single candidate scan, not two).
                if self.autocomplete_search() {
                    self.search.reset_backup = None;
                } else {
                    self.search_focus_step(true);
                }
            }
            KeyCode::BackTab | KeyCode::Up => self.search_focus_step(false),
            KeyCode::Down => self.search_focus_step(true),
            KeyCode::Left => {
                self.search.cursor = self.search.stepped_cursor(false);
            }
            // At the end of the text: on to the buttons of the field.
            KeyCode::Right
                if self.search.cursor >= self.search.value(self.search.field).chars().count()
                    && self.search.clear_button_shown() =>
            {
                self.search.select_all = false;
                self.search.field_button = Some(match self.search.or_button_shown() {
                    true => FieldButton::Or,
                    false => FieldButton::Clear,
                });
            }
            KeyCode::Right => {
                self.search.cursor = self.search.stepped_cursor(true);
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.clear_active_search_field();
            }
            // Alt+Backspace is the reliable clear chord: terminals encode it
            // distinctly (ESC DEL), unlike Ctrl/Shift+Backspace which many
            // terminals collapse into a plain Backspace byte.
            KeyCode::Backspace
                if key.modifiers.intersects(
                    KeyModifiers::ALT | KeyModifiers::CONTROL | KeyModifiers::SHIFT,
                ) =>
            {
                self.clear_active_search_field();
            }
            KeyCode::Home => self.search.cursor = 0,
            KeyCode::End => {
                self.search.cursor = self.search.value(self.search.field).chars().count();
            }
            // Date fields are masked inputs: digits append (dashes appear on
            // their own), everything else is ignored, Backspace/Delete drop
            // the last digit. Cursor stays pinned at the end.
            KeyCode::Char(ch)
                if matches!(
                    self.search.field,
                    SearchField::DateFrom | SearchField::DateTo
                ) && !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                // Masked input: invalid digits and non-digits are swallowed.
                if let Some(next) = input_edit::date_input(self.search.value(self.search.field), ch)
                {
                    *self.search.value_mut() = next;
                    self.search.cursor = self.search.value(self.search.field).chars().count();
                    self.search.reset_backup = None;
                }
            }
            KeyCode::Backspace | KeyCode::Delete
                if matches!(
                    self.search.field,
                    SearchField::DateFrom | SearchField::DateTo
                ) =>
            {
                *self.search.value_mut() =
                    input_edit::date_backspace(self.search.value(self.search.field));
                self.search.cursor = self.search.value(self.search.field).chars().count();
                self.search.reset_backup = None;
            }
            KeyCode::Backspace => {
                if self.search.cursor > 0 {
                    // " OR " deletes atomically: one Backspace removes the
                    // whole separator instead of leaving " OR"/" O" litter.
                    let atomic_or = SearchState::multi_value_separator(self.search.field).is_some();
                    let (next, cursor) = input_edit::backspace(
                        self.search.value(self.search.field),
                        self.search.cursor,
                        atomic_or,
                    );
                    *self.search.value_mut() = next;
                    self.search.cursor = cursor;
                    self.search.reset_backup = None;
                    self.maybe_confirm_empty_or_block();
                }
            }
            KeyCode::Delete => {
                let value = self.search.value(self.search.field);
                if self.search.cursor < value.chars().count() {
                    let (next, cursor) = input_edit::delete(value, self.search.cursor);
                    *self.search.value_mut() = next;
                    self.search.cursor = cursor;
                    self.search.reset_backup = None;
                    self.maybe_confirm_empty_or_block();
                }
            }
            KeyCode::Char(ch)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                let (next, cursor) = input_edit::insert(
                    self.search.value(self.search.field),
                    self.search.cursor,
                    ch,
                );
                *self.search.value_mut() = next;
                self.search.cursor = cursor;
                self.search.reset_backup = None;
            }
            _ => {}
        }
        false
    }
}

#[cfg(test)]
mod ops_tests {
    use super::validate_date;

    #[test]
    fn empty_date_means_no_bound() {
        assert_eq!(validate_date("  "), Ok(None));
    }

    #[test]
    fn valid_date_is_a_bound() {
        assert_eq!(validate_date(" 2024-01-15 "), Ok(Some("2024-01-15".into())));
    }

    #[test]
    fn invalid_date_is_rejected_with_hint() {
        let err = validate_date("2024-13-99").unwrap_err();
        assert!(err.contains("YYYY-MM-DD"), "{err}");
    }
}

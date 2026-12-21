//! What was typed before, where text is typed: commit messages, branch
//! names, tag names (ticket G-0021), searches of the find bars and of
//! the `:` bar. Kept per repository in
//! `.git/ghh/inputs.json`; `↑` / `↓` walk it, filtered by what is typed.
//! With `complete_from_repo` the repository's own messages and names are
//! offered after it.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The inputs that have a history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    Message,
    Branch,
    Tag,
    /// What was searched for inside a diff (the find bar).
    Find,
    /// What the `:` bar of the commit list went to.
    Go,
}

/// One remembered text, as it is written to the file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Entry {
    text: String,
    /// When it was last used: a counter, larger = later.
    used: u64,
}

/// The content of `inputs.json`: one list per kind of input, in no
/// particular order (`used` says which entry is newer). A list missing
/// from the file is read as empty.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Lists {
    messages: Vec<Entry>,
    branches: Vec<Entry>,
    tags: Vec<Entry>,
    finds: Vec<Entry>,
    gos: Vec<Entry>,
}

impl Lists {
    /// The list of one kind.
    fn of(&mut self, kind: InputKind) -> &mut Vec<Entry> {
        match kind {
            InputKind::Message => &mut self.messages,
            InputKind::Branch => &mut self.branches,
            InputKind::Tag => &mut self.tags,
            InputKind::Find => &mut self.finds,
            InputKind::Go => &mut self.gos,
        }
    }

    /// Every list, for what counts across them: the newest use and
    /// the limit.
    fn all(&mut self) -> [&mut Vec<Entry>; 5] {
        [&mut self.messages, &mut self.branches, &mut self.tags, &mut self.finds, &mut self.gos]
    }
}

/// How many entries a repository keeps when the settings say nothing:
/// the three lists together.
pub const DEFAULT_KEEP: usize = 1000;
/// The most a repository keeps, whatever the settings ask for.
pub const MOST_KEPT: usize = 10_000;

/// The input history of one repository. The default one (`Default`) has
/// no file: it remembers nothing.
#[derive(Default)]
pub struct InputHistory {
    lists: Lists,
    /// `None`: nothing is read and nothing is written (history off, or
    /// not a repository).
    file: Option<PathBuf>,
    /// The limit: entries kept in the three lists together. 0 keeps none.
    keep: usize,
}

impl InputHistory {
    /// `on`: read what earlier runs left and save every addition.
    /// `keep`: the limit from the settings; `None` is `DEFAULT_KEEP`, and
    /// more than `MOST_KEPT` is `MOST_KEPT`.
    pub fn load(repo: &Path, on: bool, keep: Option<usize>) -> Self {
        let file = (on.then(|| git2::Repository::discover(repo).ok()).flatten())
            .map(|repository| repository.path().join("ghh").join("inputs.json"));
        let mut history = Self {
            lists: Lists::default(),
            file,
            keep: keep.unwrap_or(DEFAULT_KEEP).min(MOST_KEPT),
        };
        history.reload();
        history
    }

    /// Take the file as it is now: another ghh on this repository may
    /// have added to it. A file that cannot be read leaves what is here.
    fn reload(&mut self) {
        let read = (self.file.as_deref())
            .and_then(|file| std::fs::read_to_string(file).ok())
            .and_then(|text| serde_json::from_str::<Lists>(&text).ok());
        if let Some(lists) = read {
            self.lists = lists;
        }
    }

    /// Write the lists to the file (nothing without one). A failure is
    /// ignored and not reported.
    fn save(&self) {
        if !crate::settings::saving() {
            return;
        }
        let Some(file) = &self.file else {
            return;
        };
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_string_pretty(&self.lists) {
            let _ = std::fs::write(file, json);
        }
    }

    /// What was typed for `kind`, newest first.
    pub fn entries(&self, kind: InputKind) -> Vec<String> {
        let list = match kind {
            InputKind::Message => &self.lists.messages,
            InputKind::Branch => &self.lists.branches,
            InputKind::Tag => &self.lists.tags,
            InputKind::Find => &self.lists.finds,
            InputKind::Go => &self.lists.gos,
        };
        let mut sorted: Vec<&Entry> = list.iter().collect();
        sorted.sort_by_key(|entry| std::cmp::Reverse(entry.used));
        sorted.into_iter().map(|entry| entry.text.clone()).collect()
    }

    /// `text` was accepted for `kind`: it is the newest entry now (an
    /// entry that was there already moves to the front). Over the limit,
    /// the entry used longest ago goes, whichever list it is in.
    pub fn add(&mut self, kind: InputKind, text: &str) {
        let text = text.trim();
        if text.is_empty() || self.file.is_none() || self.keep == 0 {
            return;
        }
        // Read first, so what another ghh added since is not written over.
        self.reload();
        // One counter for the three lists: "used longest ago" can then be
        // told across them.
        let newest = (self.lists.all().iter())
            .flat_map(|list| list.iter().map(|entry| entry.used))
            .max()
            .unwrap_or(0);
        let list = self.lists.of(kind);
        list.retain(|entry| entry.text != text);
        list.push(Entry {
            text: text.to_string(),
            used: newest + 1,
        });
        // Over the limit: drop the oldest until it fits.
        loop {
            let total: usize = self.lists.all().iter().map(|list| list.len()).sum();
            if total <= self.keep {
                break;
            }
            let oldest = (self.lists.all().iter())
                .flat_map(|list| list.iter().map(|entry| entry.used))
                .min()
                .unwrap_or(0);
            for list in self.lists.all() {
                list.retain(|entry| entry.used != oldest);
            }
        }
        self.save();
    }

    /// Forget one entry (`Ctrl+X` while it is in the input).
    /// Returns whether there was such an entry.
    pub fn remove(&mut self, kind: InputKind, text: &str) -> bool {
        self.reload();
        let list = self.lists.of(kind);
        let before = list.len();
        list.retain(|entry| entry.text != text);
        let removed = list.len() != before;
        if removed {
            self.save();
        }
        removed
    }
}

/// The candidates for what is typed: `history` (newest first), then
/// `existing`, each once. Every word typed must be in a candidate (case
/// ignored); those that start with the text come first. Nothing typed:
/// all of them, in that order. What is typed itself is no candidate.
pub fn candidates(history: &[String], existing: &[String], typed: &str) -> Vec<String> {
    let typed_lower = typed.trim().to_lowercase();
    let words: Vec<&str> = typed_lower.split_whitespace().collect();
    let mut seen = std::collections::HashSet::new();
    let (mut starting, mut containing) = (Vec::new(), Vec::new());
    for candidate in history.iter().chain(existing) {
        let lower = candidate.to_lowercase();
        // Skipped: the typed text itself, a candidate missing a typed
        // word, and one that was offered already.
        if candidate.trim() == typed.trim()
            || !words.iter().all(|word| lower.contains(word))
            || !seen.insert(candidate.as_str())
        {
            continue;
        }
        match !typed_lower.is_empty() && lower.starts_with(&typed_lower) {
            true => starting.push(candidate.clone()),
            false => containing.push(candidate.clone()),
        }
    }
    starting.extend(containing);
    starting
}

/// `found` as the row of suggestions shows it: what starts with `typed`
/// first, each group from the shortest to the longest (a message counts
/// by its first line); of equal length, in the given order. Nothing
/// typed: as given.
pub fn shortest_first(mut found: Vec<String>, typed: &str) -> Vec<String> {
    let typed = typed.trim().to_lowercase();
    if !typed.is_empty() {
        found.sort_by_cached_key(|candidate| {
            let first = candidate.lines().next().unwrap_or("");
            (!first.to_lowercase().starts_with(&typed), first.chars().count())
        });
    }
    found
}

/// A walk through candidates with `↑` / `↓`: what was typed before it
/// started is kept and comes back at its end.
#[derive(Debug, Clone, PartialEq)]
pub struct Walk {
    /// What was in the input when the walk started.
    pub draft: String,
    /// The candidates, in the order `↑` goes through them.
    pub list: Vec<String>,
    /// The candidate in the input; `None` before the first step.
    pub at: Option<usize>,
}

impl Walk {
    pub fn new(draft: String, list: Vec<String>) -> Self {
        Self { draft, list, at: None }
    }

    /// `older`: the next candidate (stays on the last one). Not `older`:
    /// the one before, and from the first one back to the draft. Returns
    /// the text for the input; `None` when the walk is over (the draft is
    /// then the text to put back).
    pub fn step(&mut self, older: bool) -> Option<&str> {
        self.at = match (self.at, older) {
            (None, true) if !self.list.is_empty() => Some(0),
            (None, _) => None,
            (Some(at), true) => Some((at + 1).min(self.list.len() - 1)),
            (Some(0), false) => None,
            (Some(at), false) => Some(at - 1),
        };
        self.at.map(|at| self.list[at].as_str())
    }

    /// "history 3 / 12", for the popup that shows the walk.
    pub fn label(&self) -> Option<String> {
        self.at.map(|at| format!("history {} / {}", at + 1, self.list.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    /// History first, then what exists; filtered by every word typed,
    /// what starts with the text first, nothing twice, never the text itself.
    #[test]
    fn suggestions_stand_from_the_shortest_match_to_the_longest() {
        let list = |names: &[&str]| names.iter().map(|name| name.to_string()).collect::<Vec<_>>();
        let found = list(&["zz abc and more", "abcd more more more", "abcdef", "x-abc", "ABCD", "abcx"]);
        assert_eq!(
            shortest_first(found.clone(), "abc"),
            ["ABCD", "abcx", "abcdef", "abcd more more more", "x-abc", "zz abc and more"],
            "what starts with it first; of equal length, as given"
        );
        // A message counts by its subject, not by its body.
        let messages = list(&["fix: the long one", "fix: x\n\nA body of many words."]);
        assert_eq!(shortest_first(messages.clone(), "fix")[0], messages[1]);
        assert_eq!(shortest_first(found.clone(), " "), found, "nothing typed: as given");
    }

    #[test]
    fn candidates_match_what_is_typed() {
        let history = strings(&["feature/coupons", "fix/rounding", "feature/search"]);
        let existing = strings(&["main", "feature/coupons", "release/1.1", "hotfix/feature-flag"]);
        assert_eq!(
            candidates(&history, &existing, ""),
            ["feature/coupons", "fix/rounding", "feature/search", "main", "release/1.1", "hotfix/feature-flag"]
        );
        assert_eq!(
            candidates(&history, &existing, "feat"),
            ["feature/coupons", "feature/search", "hotfix/feature-flag"]
        );
        assert_eq!(candidates(&history, &existing, "FEATURE sea"), ["feature/search"]);
        assert_eq!(candidates(&history, &existing, "fix/rounding"), Vec::<String>::new());
        assert!(candidates(&history, &[], "zzz").is_empty());
    }

    /// Up walks to older entries and stops at the last; down comes back
    /// and ends on the draft.
    #[test]
    fn a_walk_keeps_the_draft() {
        let mut walk = Walk::new("my dra".into(), strings(&["one", "two"]));
        assert_eq!(walk.step(false), None, "nothing newer than the draft");
        assert_eq!(walk.step(true), Some("one"));
        assert_eq!(walk.label().as_deref(), Some("history 1 / 2"));
        assert_eq!(walk.step(true), Some("two"));
        assert_eq!(walk.step(true), Some("two"), "the last one stays");
        assert_eq!(walk.step(false), Some("one"));
        assert_eq!(walk.step(false), None);
        assert_eq!(walk.draft, "my dra");
        assert_eq!(Walk::new(String::new(), Vec::new()).step(true), None);
    }

    /// Kept on disk per repository, newest first, an entry once; over
    /// the limit the one used longest ago goes, whichever list it is in;
    /// switched off, nothing is written.
    #[test]
    fn history_is_kept_bounded_and_shared() {
        let dir = std::env::temp_dir().join(format!("ghh-inputs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git2::Repository::init(&dir).unwrap();
        let mut history = InputHistory::load(&dir, true, Some(3));
        history.add(InputKind::Branch, "one");
        history.add(InputKind::Tag, "v1");
        history.add(InputKind::Branch, "two");
        history.add(InputKind::Branch, "one");
        assert_eq!(history.entries(InputKind::Branch), ["one", "two"]);
        // A fourth entry: the tag is the one used longest ago.
        history.add(InputKind::Message, "Fix rounding\n\nTotals use Decimal.");
        assert!(history.entries(InputKind::Tag).is_empty());
        assert_eq!(history.entries(InputKind::Branch), ["one", "two"]);
        // Another ghh on the repository sees it, and adds without losing.
        let mut other = InputHistory::load(&dir, true, Some(3));
        assert_eq!(other.entries(InputKind::Message), ["Fix rounding\n\nTotals use Decimal."]);
        assert!(other.remove(InputKind::Branch, "two"));
        history.add(InputKind::Tag, "v2");
        assert_eq!(history.entries(InputKind::Branch), ["one"], "the other's removal is kept");
        // Off: nothing read, nothing written.
        let mut off = InputHistory::load(&dir, false, None);
        off.add(InputKind::Branch, "never");
        assert!(off.entries(InputKind::Branch).is_empty());
        assert!(!InputHistory::load(&dir, true, None).entries(InputKind::Branch).contains(&"never".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

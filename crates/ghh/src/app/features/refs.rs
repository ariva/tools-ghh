//! Refs screen (`Mode::Refs`): local branches, remote branches and tags as
//! lists with their details, a filter, three sort orders and a preview of
//! the selected ref's last commits (ticket G-0013). The actions on the
//! selected ref are in `ref_actions.rs` (switch, create, rename, delete,
//! upstream) and `remote_actions.rs` (fetch, push, delete on the remote);
//! this file is the list itself. "merged", the preview and the changes of
//! a previewed commit are read on background threads.

use crate::app::App;
use crate::app::editor::line::{LineEdit, edit_line};
use crate::app::features::diff_files::DiffFiles;
use crate::app::features::pins::{self, Pins};
use crate::app::models::Mode;
use crate::events::timed;
use crate::git::{self, MergeInfo, RefEntry, RefGroup, RefLogLine};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::widgets::ListState;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

/// Commits shown in the preview pane.
pub(crate) const PREVIEW_COMMITS: usize = 500;

/// Said when a key is about the commit of the commits pane and the pane
/// is not on screen: nothing is done to a commit that cannot be seen.
pub(crate) const COMMITS_HIDDEN: &str =
    "The commits are not shown (v, or a terminal of 100 columns): no commit to act on.";

/// The order of a list (`o` goes to the next one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefSort {
    /// Last update, newest first.
    Updated,
    /// By name, as git lists them.
    Name,
    /// Last checked out first (from the reflog), the rest by update.
    Recent,
}

impl RefSort {
    /// The name of the order: said in the status line, and what the
    /// session file stores.
    pub fn label(self) -> &'static str {
        match self {
            Self::Updated => "updated",
            Self::Name => "name",
            Self::Recent => "recently checked out",
        }
    }

    /// The order `o` goes to, around.
    fn next(self) -> Self {
        match self {
            Self::Updated => Self::Name,
            Self::Name => Self::Recent,
            Self::Recent => Self::Updated,
        }
    }
}

/// The pane of the Refs screen that takes `j`/`k`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum RefsFocus {
    /// The list of branches or tags.
    #[default]
    List,
    /// The last commits of the selected ref.
    Commits,
    /// The files of the commit under the cursor.
    Files,
    /// The changes of the commit under the cursor.
    Changes,
}

/// Beside the list: the cursor in the commits of the selected ref and the
/// changes of the commit under it.
#[derive(Default)]
pub struct RefsSide {
    /// The pane the movement keys drive.
    pub focus: RefsFocus,
    /// `v` hides the commits and their changes; shown by default.
    pub hidden: bool,
    /// Row of `RefsState::preview` under the cursor.
    pub selected: usize,
    /// The changes of that commit, as lines; empty until they are read.
    pub changes: Vec<String>,
    /// What `changes` belongs to: the short hash of a commit, or the key
    /// of a whole comparison.
    pub changes_for: Option<String>,
    /// First line shown of `changes`, or of the picked file's part of it.
    pub changes_scroll: usize,
    /// The files of `changes` and the one picked in the Files column.
    pub files: DiffFiles,
    /// The changes being read, with what they are for (`changes_for`).
    pub(crate) changes_rx: Option<(String, git::Reading<Vec<String>>)>,
    /// Compare view: the changes shown are those of the whole comparison,
    /// not of the commit under the cursor.
    pub whole: Option<git::Comparison>,
    /// The filter of the commits pane (`/` there): only commits of the
    /// selected ref that match all its words are shown. Empty: none.
    pub commit_filter: String,
    /// The filter is being typed into.
    pub commit_filter_input: bool,
    /// Cursor in `commit_filter`, in characters.
    pub commit_filter_cursor: usize,
    /// The filter `RefsState::preview` was read with.
    pub preview_filter: String,
    /// Set to end the reading of a preview nobody waits for any more (a
    /// filter that was typed on); each reading gets its own.
    preview_stop: Arc<AtomicBool>,
}

/// The Refs screen. One state serves the three lists (views 2, 3, 4):
/// `group` says which of them is shown.
pub struct RefsState {
    /// Every ref of the repository; `rows` picks from it.
    pub entries: Vec<RefEntry>,
    /// The list on screen: local branches, remote branches or tags.
    pub group: RefGroup,
    pub sort: RefSort,
    /// Words that must all appear in name, author or subject.
    pub filter: String,
    /// The filter line is being typed into.
    pub filter_input: bool,
    /// Cursor in `filter`, in characters.
    pub filter_cursor: usize,
    /// Indices into `entries`: the group, filtered and sorted.
    pub rows: Vec<usize>,
    pub list_state: ListState,
    /// Full name of the branch "merged" is measured against.
    pub main: Option<String>,
    /// Full names of the refs pinned by hand (`Space`), from `pins.json`.
    pub pins: Pins,
    /// Full ref name → how it stands against `main`. Fills in the background.
    pub merge: HashMap<String, MergeInfo>,
    /// Branch names, last checked out first.
    pub history: Vec<String>,
    /// The last commits of a ref, newest first: the commits pane.
    pub preview: Vec<RefLogLine>,
    /// Full name of the ref `preview` belongs to.
    pub preview_for: Option<String>,
    /// First commit drawn; follows the cursor (`side.selected`).
    pub preview_scroll: usize,
    pub side: RefsSide,
    /// When the remotes were last fetched here, if ever.
    pub last_fetch: Option<std::time::SystemTime>,
    /// What the remote says about its tags; asked beside the UI.
    pub remote_tags: RemoteTags,
    /// "merged" being counted; `None` when all of it is in.
    merge_rx: Option<Receiver<HashMap<String, MergeInfo>>>,
    /// The answer of the remote about its tags, while it is awaited.
    remote_tags_rx: Option<Receiver<git::Result<git::RemoteTagHashes>>>,
    /// The preview being read, with the ref and the filter it is for.
    preview_rx: Option<(String, String, Receiver<Vec<RefLogLine>>)>,
    /// Commits a preview holds at most.
    preview_limit: usize,
}

/// What is known about the tags of the remote (`git ls-remote --tags`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteTags {
    /// Not asked: the "Remote" column is not shown. Asked when the Tags
    /// list is on screen, unless the setting `tags_remote_check` is off;
    /// then only `r` asks.
    NotAsked,
    /// The repository has no remote to ask.
    NoRemote,
    /// `remote` was asked and has not answered yet.
    Asking { remote: String },
    /// What `remote` answered.
    Known {
        remote: String,
        tags: git::RemoteTagHashes,
    },
    /// `remote` could not be asked; `error` is what git said.
    Failed { remote: String, error: String },
}

impl RemoteTags {
    /// The remote in question, when there is one.
    pub fn remote(&self) -> Option<&str> {
        match self {
            Self::Asking { remote } | Self::Known { remote, .. } | Self::Failed { remote, .. } => {
                Some(remote)
            }
            Self::NotAsked | Self::NoRemote => None,
        }
    }
}

/// One tag against the remote: the cell of the "Remote" column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OnRemote {
    /// The remote has the tag, on the same commit.
    Yes,
    /// The remote has no tag of that name.
    No,
    /// The remote has a tag of that name on another commit: this hash.
    Differs(String),
    /// Not known yet.
    Asking,
    /// The remote did not answer.
    Unknown,
    /// There is no remote.
    NoRemote,
}

/// Title of the list pane, in the pieces it is drawn and clicked by.
pub(crate) struct ListTitle {
    /// Local and Remote, the two halves of the Branches view, each a
    /// thing to click. `None` in the tags.
    pub names: Option<[String; 2]>,
    /// The list on screen in words, "Local branches" or "Remote
    /// branches", after the names. Empty in the tags and in a pane too
    /// narrow for it.
    pub label: &'static str,
    /// What follows: filter, sort, age of the last fetch. In the tags
    /// the whole title.
    pub rest: String,
}

impl ListTitle {
    /// Gap between the two names.
    pub(crate) const GAP: &'static str = "  ";
    /// What stands between the names and the label.
    pub(crate) const BEFORE_LABEL: &'static str = " \u{b7} ";

    fn width(&self) -> usize {
        let names = self.names.as_ref().map_or(0, |[local, remote]| {
            1 + local.chars().count() + Self::GAP.len() + remote.chars().count()
        });
        let label = match self.label {
            "" => 0,
            label => Self::BEFORE_LABEL.chars().count() + label.len(),
        };
        names + label + self.rest.chars().count()
    }

    /// Columns `[start, end)` of Local and of Remote, counted from the
    /// left border of the pane.
    pub(crate) fn zones(&self) -> Option<[(u16, u16); 2]> {
        let [local, remote] = self.names.as_ref()?;
        let len = |text: &str| text.chars().count() as u16;
        // The corner of the border, then one space.
        let local_end = 2 + len(local);
        let remote_start = local_end + len(Self::GAP);
        Some([(2, local_end), (remote_start, remote_start + len(remote))])
    }
}

/// The names of two readings in the debug log.
const MERGED: &str = "which branches and tags are merged";
fn commits_of(full_name: &str) -> String {
    let starts = ["refs/heads/", "refs/remotes/", "refs/tags/"];
    let name = starts.iter().find_map(|start| full_name.strip_prefix(start)).unwrap_or(full_name);
    format!("commits of {name}")
}

impl RefsState {
    /// The list is read here (one `for-each-ref`, 24 ms for a thousand
    /// refs on a 568k-commit repository); the expensive columns are not.
    pub fn load(
        repo_path: &Path,
        main_setting: Option<&str>,
        group: RefGroup,
    ) -> git::Result<Self> {
        let mut state = Self {
            entries: git::list_refs(repo_path)?,
            group,
            sort: RefSort::Updated,
            filter: String::new(),
            filter_input: false,
            filter_cursor: 0,
            rows: Vec::new(),
            list_state: ListState::default(),
            main: git::main_branch(repo_path, main_setting),
            pins: pins::load(repo_path),
            merge: HashMap::new(),
            history: git::checkout_history(repo_path),
            preview: Vec::new(),
            preview_for: None,
            preview_scroll: 0,
            side: RefsSide::default(),
            last_fetch: git::last_fetch(repo_path),
            remote_tags: RemoteTags::NotAsked,
            merge_rx: None,
            remote_tags_rx: None,
            preview_rx: None,
            preview_limit: PREVIEW_COMMITS,
        };
        state.spawn_merge_info(repo_path);
        state.rebuild_rows();
        state.select_start();
        Ok(state)
    }

    /// What is checked out in another repository, for the panes of the
    /// Repositories view: one entry, `HEAD`, shown as `name`, with the
    /// last `limit` commits as its preview. `poll` is handed that
    /// repository. Nothing is read here.
    pub(crate) fn of_head(name: &str, limit: usize) -> Self {
        Self::of_revisions(&[(name, "HEAD")], limit)
    }

    /// The same for several, each with the name it is shown by: anything
    /// `git log` takes, a range too. The first is selected.
    pub(crate) fn of_revisions(revisions: &[(&str, &str)], limit: usize) -> Self {
        let mut state = Self::empty(RefGroup::Local);
        state.entries = (revisions.iter()).map(|(name, revision)| RefEntry {
            group: RefGroup::Local,
            name: name.to_string(),
            full_name: revision.to_string(),
            hash: String::new(),
            updated: 0,
            updated_text: String::new(),
            author: String::new(),
            subject: String::new(),
            upstream: None,
            upstream_ahead_behind: None,
            upstream_gone: false,
            is_head: true,
            annotated: false,
            worktree: None,
        }).collect();
        state.rows = (0..revisions.len()).collect();
        state.list_state.select(Some(0));
        state.preview_limit = limit;
        state
    }

    /// A screen with nothing in it: `of_head` and the tests fill it.
    pub(crate) fn empty(group: RefGroup) -> Self {
        Self {
            entries: Vec::new(),
            group,
            sort: RefSort::Updated,
            filter: String::new(),
            filter_input: false,
            filter_cursor: 0,
            rows: Vec::new(),
            list_state: ListState::default(),
            main: None,
            pins: Pins::new(),
            merge: HashMap::new(),
            history: Vec::new(),
            preview: Vec::new(),
            preview_for: None,
            preview_scroll: 0,
            side: RefsSide::default(),
            last_fetch: None,
            remote_tags: RemoteTags::NotAsked,
            merge_rx: None,
            remote_tags_rx: None,
            preview_rx: None,
            preview_limit: PREVIEW_COMMITS,
        }
    }

    /// Branches first, tags after: a thousand tags take seconds to count
    /// and nobody should wait for them to see whether a branch is merged.
    fn spawn_merge_info(&mut self, repo_path: &Path) {
        let Some(base) = self.main.clone() else {
            return;
        };
        let repo_path = repo_path.to_path_buf();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for prefixes in [&["refs/heads", "refs/remotes"][..], &["refs/tags"][..]] {
                match timed(MERGED.into(), || git::merge_info(&repo_path, &base, prefixes)) {
                    Ok(info) => {
                        if tx.send(info).is_err() {
                            return; // screen closed
                        }
                    }
                    Err(e) => tracing::debug!("merge info for {prefixes:?} failed: {e}"),
                }
            }
        });
        self.merge_rx = Some(rx);
    }

    /// Ask the remote which tags it has: one `git ls-remote --tags` on a
    /// thread of its own, since a remote takes a second and may not
    /// answer at all. The answer is taken in `poll`.
    fn spawn_remote_tags(&mut self, repo_path: &Path) {
        let Some(remote) = git::default_remote(repo_path) else {
            self.remote_tags = RemoteTags::NoRemote;
            return;
        };
        let repo_path = repo_path.to_path_buf();
        let (tx, rx) = mpsc::channel();
        let asked = remote.clone();
        thread::spawn(move || {
            // The screen may be closed by now: nobody to tell.
            let _ = tx.send(timed(format!("tags of {asked}"), || git::remote_tags(&repo_path, &asked)));
        });
        self.remote_tags = RemoteTags::Asking { remote };
        self.remote_tags_rx = Some(rx);
    }

    /// What the remote said about its tags is out of date: after `r`, a
    /// fetch, a push, a delete there. It is asked again the next time the
    /// Tags list is on screen (`poll`).
    pub(crate) fn ask_remote_tags_again(&mut self) {
        self.remote_tags = RemoteTags::NotAsked;
        self.remote_tags_rx = None;
    }

    /// Whether the tag `entry` is on the remote, as far as it is known.
    pub fn on_remote(&self, entry: &RefEntry) -> OnRemote {
        match &self.remote_tags {
            RemoteTags::NotAsked | RemoteTags::Asking { .. } => OnRemote::Asking,
            RemoteTags::NoRemote => OnRemote::NoRemote,
            RemoteTags::Failed { .. } => OnRemote::Unknown,
            RemoteTags::Known { tags, .. } => match tags.get(&entry.name) {
                None => OnRemote::No,
                Some(hashes) if hashes.contains(&entry.hash) => OnRemote::Yes,
                // The commit when the remote names one, else the object.
                Some(hashes) => OnRemote::Differs(hashes.last().cloned().unwrap_or_default()),
            },
        }
    }

    /// True while "merged" is still being counted for some refs.
    pub fn merge_loading(&self) -> bool {
        self.merge_rx.is_some()
    }

    /// The ref under the cursor; `None` when the list is empty.
    pub fn selected(&self) -> Option<&RefEntry> {
        let row = self.list_state.selected()?;
        self.entries.get(*self.rows.get(row)?)
    }

    /// Refs of `group` before the filter.
    fn total_of(&self, group: RefGroup) -> usize {
        self.entries.iter().filter(|entry| entry.group == group).count()
    }

    /// Title of the list pane for a pane `width` columns wide. Drawing
    /// and the click on a name both read it.
    pub(crate) fn list_title(&self, width: u16) -> ListTitle {
        let count = |group: RefGroup| {
            let total = self.total_of(group);
            if group == self.group && !self.filter.is_empty() {
                format!("{} of {total}", self.rows.len())
            } else {
                total.to_string()
            }
        };
        let mut rest = String::new();
        if !self.filter.is_empty() {
            rest.push_str(&format!(" \u{b7} filter: {}", self.filter));
        }
        rest.push_str(&format!(" \u{b7} sort: {} ", self.sort.label()));
        if self.group == RefGroup::Remote {
            // The list is only as fresh as the last fetch: say when that was.
            let fetched = match self.last_fetch.and_then(|at| at.elapsed().ok()) {
                Some(ago) => format!("fetched {}", crate::app::features::undo::age_text(ago.as_secs())),
                None => "never fetched here".to_string(),
            };
            rest.push_str(&format!("\u{b7} {fetched} (f) "));
        }
        if self.group == RefGroup::Tag {
            return ListTitle { names: None, label: "", rest: format!(" Tags ({}){rest}", count(RefGroup::Tag)) };
        }
        // The one shown stands in brackets.
        let names = |counted: bool| {
            [(RefGroup::Local, "Local"), (RefGroup::Remote, "Remote")].map(|(group, name)| {
                let text = if counted { format!("{name} {}", count(group)) } else { name.to_string() };
                if group == self.group { format!("[{text}]") } else { text }
            })
        };
        let label = if self.group == RefGroup::Local { "Local branches" } else { "Remote branches" };
        let room = usize::from(width.saturating_sub(2));
        // A pane too narrow for all of it: the counts go first, then the
        // label; the names stay. What is still too long is cut at the
        // right border.
        let mut title = ListTitle { names: Some(names(true)), label, rest };
        if title.width() > room {
            title.names = Some(names(false));
        }
        if title.width() > room {
            title.label = "";
        }
        title
    }

    /// Short name of the branch `git switch -` would go to.
    pub fn previous_branch(&self) -> Option<&str> {
        let current = self
            .entries
            .iter()
            .find(|entry| entry.is_head)
            .map(|entry| entry.name.as_str());
        self.history
            .iter()
            .map(String::as_str)
            .find(|name| Some(*name) != current && self.local(name).is_some())
    }

    /// The local branch with this short name, if it exists.
    fn local(&self, name: &str) -> Option<&RefEntry> {
        self.entries
            .iter()
            .find(|entry| entry.group == RefGroup::Local && entry.name == name)
    }

    /// The local branch tracking the remote branch `remote_name`.
    pub fn tracking_local(&self, remote_name: &str) -> Option<&RefEntry> {
        self.entries.iter().find(|entry| {
            entry.group == RefGroup::Local && entry.upstream.as_deref() == Some(remote_name)
        })
    }

    /// The place of a branch that is on top by itself and cannot be
    /// unpinned: the main branch of the repository, then `main`, then
    /// `master`, also those of a remote. `None`: any other ref.
    pub(crate) fn always_pinned(&self, entry: &RefEntry) -> Option<u8> {
        // `origin/feature/x` is the branch `feature/x`.
        let of_remote = |name: &'_ str| name.split_once('/').map_or(0, |(remote, _)| remote.len() + 1);
        let name = match entry.group {
            RefGroup::Local => entry.name.as_str(),
            RefGroup::Remote => &entry.name[of_remote(&entry.name)..],
            RefGroup::Tag => return None,
        };
        let main = self.main.as_deref().and_then(|full| {
            full.strip_prefix("refs/heads/")
                .or_else(|| full.strip_prefix("refs/remotes/").map(|short| &short[of_remote(short)..]))
        });
        let first = [main, Some("main"), Some("master")];
        first.iter().position(|top| *top == Some(name)).map(|at| at as u8)
    }

    /// On top of its list: by itself or by hand.
    pub fn is_pinned(&self, entry: &RefEntry) -> bool {
        self.always_pinned(entry).is_some() || self.pins.contains(&entry.full_name)
    }

    /// Apply group, filter, sort and pins; the cursor stays on its ref when the
    /// ref is still shown, else on the same row.
    pub fn rebuild_rows(&mut self) {
        let keep = self.selected().map(|entry| entry.full_name.clone());
        let row = self.list_state.selected().unwrap_or(0);
        let words: Vec<String> = self
            .filter
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        let mut rows: Vec<usize> = (0..self.entries.len())
            .filter(|&index| {
                let entry = &self.entries[index];
                entry.group == self.group && {
                    let text =
                        format!("{} {} {}", entry.name, entry.author, entry.subject).to_lowercase();
                    words.iter().all(|word| text.contains(word))
                }
            })
            .collect();
        let entries = &self.entries;
        let by_update = |a: &usize, b: &usize| entries[*b].updated.cmp(&entries[*a].updated);
        match self.sort {
            // `for-each-ref` hands the refs over by name already.
            RefSort::Name => {}
            RefSort::Updated => rows.sort_by(by_update),
            RefSort::Recent => {
                let rank = |index: &usize| {
                    self.history
                        .iter()
                        .position(|name| *name == entries[*index].name)
                        .unwrap_or(usize::MAX)
                };
                rows.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| by_update(a, b)));
            }
        }
        // The pinned ones on top; a stable sort, so each part keeps the
        // order from above.
        rows.sort_by_cached_key(|&index| {
            let entry = &self.entries[index];
            match self.always_pinned(entry) {
                Some(rank) => rank,
                None if self.pins.contains(&entry.full_name) => u8::MAX - 1,
                None => u8::MAX,
            }
        });
        self.rows = rows;
        let at = keep
            .and_then(|name| {
                self.rows
                    .iter()
                    .position(|&index| self.entries[index].full_name == name)
            })
            .unwrap_or(row);
        self.select_row(at);
    }

    /// Put the cursor on `row` (clamped; nothing selected in an empty list).
    /// Another row is another ref: the commits pane starts at its top.
    fn select_row(&mut self, row: usize) {
        let was = self.list_state.selected();
        let to = (!self.rows.is_empty()).then(|| row.min(self.rows.len() - 1));
        self.list_state.select(to);
        if was != to {
            self.preview_scroll = 0;
            self.side.selected = 0;
        }
    }

    /// Select the ref with this full name when the list has it.
    pub(crate) fn select_named(&mut self, full_name: Option<&str>) {
        let row = full_name.and_then(|name| {
            (self.rows.iter()).position(|&index| self.entries[index].full_name == name)
        });
        if let Some(row) = row {
            self.select_row(row);
        }
    }

    /// The checked-out branch when the group shows it, else the first row.
    fn select_start(&mut self) {
        let head = self
            .rows
            .iter()
            .position(|&index| self.entries[index].is_head);
        *self.list_state.offset_mut() = 0;
        self.list_state.select(None);
        self.select_row(head.unwrap_or(0));
    }

    /// Move the cursor by `delta` rows, stopping at the first and the last.
    pub fn select_by(&mut self, delta: isize) {
        let row = self.list_state.selected().unwrap_or(0);
        self.select_row(row.saturating_add_signed(delta));
    }

    /// Show another of the three lists, the cursor at its start.
    pub fn set_group(&mut self, group: RefGroup) {
        if self.group != group {
            self.group = group;
            self.rebuild_rows();
            self.select_start();
        }
    }

    /// Move the cursor in the commits of the selected ref.
    pub fn select_commit_by(&mut self, delta: isize) {
        self.side.selected = self
            .side
            .selected
            .saturating_add_signed(delta)
            .min(self.preview.len().saturating_sub(1));
    }

    /// What the changes pane is to show, as `side.changes_for` names it:
    /// the whole comparison, else the commit under the cursor. `None`:
    /// there is none.
    pub fn wanted_changes(&self) -> Option<String> {
        match &self.side.whole {
            Some(comparison) => Some(comparison.key()),
            None => self.preview.get(self.side.selected).map(|commit| commit.short_hash.clone()),
        }
    }

    /// `side.changes` is the text wanted, not the one of the commit
    /// before it while the new one is read.
    pub fn changes_shown(&self) -> bool {
        let wanted = self.wanted_changes();
        wanted.is_some() && wanted == self.side.changes_for
    }

    /// A key while the filter of the commits pane is typed. What the pane
    /// shows is read again by `poll`, which sees that the text changed.
    pub(crate) fn type_commit_filter(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Enter => self.side.commit_filter_input = false,
            KeyCode::Esc => {
                self.side.commit_filter_input = false;
                self.side.commit_filter.clear();
                self.side.commit_filter_cursor = 0;
            }
            KeyCode::Down => self.select_commit_by(1),
            KeyCode::Up => self.select_commit_by(-1),
            _ => {
                let side = &mut self.side;
                let edit = edit_line(&mut side.commit_filter, &mut side.commit_filter_cursor, key);
                // Other commits: the cursor on the newest that matches.
                if edit == LineEdit::Changed {
                    side.selected = 0;
                }
            }
        }
    }

    /// Move the pick in the Files column by `delta` rows.
    pub fn move_file_by(&mut self, delta: isize) {
        // Not while "Reading…" stands for the patch.
        if self.changes_shown() {
            self.side.files.move_row(delta, &mut self.side.changes_scroll);
        }
    }

    /// Scroll the changes by `delta` lines, stopping at both ends.
    pub fn scroll_changes(&mut self, delta: isize) {
        let max = self.side.files.shown(&self.side.changes).len().saturating_sub(1);
        self.side.changes_scroll = self.side.changes_scroll.saturating_add_signed(delta).min(max);
    }

    /// Show or hide the commits and their changes; the list has the focus
    /// when they go.
    pub fn show_side(&mut self, shown: bool) {
        self.side.hidden = !shown;
        if !shown {
            self.side.focus = RefsFocus::List;
        }
    }

    /// Read the changes of the commit under the cursor when they are not
    /// the ones shown; one at a time, like the preview.
    fn poll_changes(&mut self, repo_path: &Path) {
        if let Some((hash, rx)) = self.side.changes_rx.take() {
            match rx.try_recv() {
                Ok(lines) => {
                    self.side.files.set(&lines);
                    self.side.changes = lines;
                    self.side.changes_for = Some(hash);
                    self.side.changes_scroll = 0;
                }
                Err(TryRecvError::Empty) => self.side.changes_rx = Some((hash, rx)),
                // The thread died without an answer: asked again below.
                Err(TryRecvError::Disconnected) => {}
            }
        }
        // The commits on screen are those of the selected ref, or nothing
        // is asked: the cursor would name a commit of another ref.
        let current = self.selected().map(|entry| &entry.full_name) == self.preview_for.as_ref();
        let wanted = self.wanted_changes().filter(|_| current || self.side.whole.is_some());
        // Nothing to read: the pane is hidden, a read is under way (the next
        // poll looks again), or these changes are the ones shown.
        if self.side.hidden || self.side.changes_rx.is_some() || wanted == self.side.changes_for {
            return;
        }
        let Some(hash) = wanted else {
            self.side.changes.clear();
            self.side.files.clear();
            self.side.changes_for = None;
            return;
        };
        let reading = match &self.side.whole {
            Some(comparison) => comparison.read_patch(repo_path),
            None => {
                let (repo_path, rev) = (repo_path.to_path_buf(), hash.clone());
                git::Reading::of(move || match timed(format!("changes of {rev}"), || {
                    git::changes_text(&repo_path, &git::ChangesOf::Commit(rev.clone()))
                }) {
                    Ok(text) => text.lines().map(String::from).collect(),
                    Err(e) => vec!["The changes cannot be shown.".into(), e.to_string()],
                })
            }
        };
        self.side.changes_rx = Some((hash, reading));
    }

    /// Take what the background threads finished and start the preview of
    /// the selected ref when it is not the one shown. One preview is read
    /// at a time, so holding `j` reads the row the cursor stops on, not
    /// every row it passes.
    pub fn poll(&mut self, repo_path: &Path, ask_remote: bool) {
        // "merged": everything that has arrived. The thread sends twice,
        // branches then tags, and hangs up when it is done.
        if let Some(rx) = self.merge_rx.take() {
            loop {
                match rx.try_recv() {
                    Ok(info) => self.merge.extend(info),
                    Err(TryRecvError::Empty) => {
                        self.merge_rx = Some(rx);
                        break;
                    }
                    Err(TryRecvError::Disconnected) => break,
                }
            }
        }
        // Tags on the remote: asked when the Tags list is first shown, so
        // that a look at the branches costs no question to the remote.
        if ask_remote
            && self.group == RefGroup::Tag
            && matches!(self.remote_tags, RemoteTags::NotAsked)
        {
            self.spawn_remote_tags(repo_path);
        }
        if let (Some(rx), RemoteTags::Asking { remote }) =
            (self.remote_tags_rx.take(), &self.remote_tags)
        {
            let remote = remote.clone();
            match rx.try_recv() {
                Ok(Ok(tags)) => self.remote_tags = RemoteTags::Known { remote, tags },
                Ok(Err(e)) => {
                    tracing::debug!("tags of {remote} not read: {}", crate::events::without_passwords(&e.to_string()));
                    self.remote_tags = RemoteTags::Failed {
                        remote,
                        error: e.to_string(),
                    };
                }
                Err(TryRecvError::Empty) => self.remote_tags_rx = Some(rx),
                Err(TryRecvError::Disconnected) => {
                    self.remote_tags = RemoteTags::Failed {
                        remote,
                        error: "the question stopped without an answer".into(),
                    };
                }
            }
        }
        if let Some((name, filter, rx)) = self.preview_rx.take() {
            match rx.try_recv() {
                Ok(lines) => {
                    self.preview = lines;
                    self.preview_for = Some(name);
                    self.side.preview_filter = filter;
                    // Another ref may have fewer commits: the cursor stays inside.
                    self.select_commit_by(0);
                }
                Err(TryRecvError::Empty) => self.preview_rx = Some((name, filter, rx)),
                Err(TryRecvError::Disconnected) => {}
            }
        }
        let wanted = self.selected().map(|entry| entry.full_name.clone());
        // A reading for another ref or another filter: nobody waits for
        // it. With a filter it may walk the whole history, so it is told
        // to stop rather than waited for.
        if let Some((name, filter, _)) = &self.preview_rx
            && (Some(name) != wanted.as_ref() || *filter != self.side.commit_filter)
        {
            self.side.preview_stop.store(true, Ordering::Relaxed);
            self.preview_rx = None;
        }
        let shown = wanted == self.preview_for && self.side.commit_filter == self.side.preview_filter;
        if self.preview_rx.is_none() && !shown {
            match wanted {
                Some(name) => self.spawn_preview(repo_path, name),
                None => {
                    self.preview.clear();
                    self.preview_for = None;
                }
            }
        }
        self.poll_changes(repo_path);
    }

    /// What is being read now, for the debug log: the commits of the ref,
    /// the changes of a commit, "merged", the tags of the remote.
    pub(crate) fn being_read(&self) -> [Option<String>; 4] {
        [
            self.preview_rx.as_ref().map(|(name, ..)| commits_of(name)),
            self.side.changes_rx.as_ref().map(|(of, _)| match self.side.whole {
                Some(_) => "changes of the whole comparison".to_string(),
                None => format!("changes of {of}"),
            }),
            self.merge_rx.as_ref().map(|_| MERGED.to_string()),
            match &self.remote_tags {
                RemoteTags::Asking { remote } => Some(format!("tags of {remote}")),
                _ => None,
            },
        ]
    }

    /// Read the last commits of `full_name` on a thread; `poll` takes them.
    /// A ref that cannot be read gives an empty preview.
    fn spawn_preview(&mut self, repo_path: &Path, full_name: String) {
        let (repo_path, base, name) = (
            repo_path.to_path_buf(),
            self.main.clone(),
            full_name.clone(),
        );
        let filter = self.side.commit_filter.clone();
        let limit = self.preview_limit;
        let stop = Arc::new(AtomicBool::new(false));
        self.side.preview_stop = stop.clone();
        let (tx, rx) = mpsc::channel();
        let wanted = filter.clone();
        thread::spawn(move || {
            let read = || git::ref_log(&repo_path, &name, base.as_deref(), limit, &wanted, &stop);
            let lines = timed(commits_of(&name), read)
                .inspect_err(|e| tracing::debug!("preview of {name} failed: {e}"))
                .unwrap_or_default();
            let _ = tx.send(lines);
        });
        self.preview_rx = Some((full_name, filter, rx));
    }

    /// Commits a preview holds at most.
    pub fn preview_limit(&self) -> usize {
        self.preview_limit
    }

    /// The commits pane is being read: with a filter that can take a
    /// while, and the pane says so.
    pub fn preview_reading(&self) -> bool {
        self.preview_rx.is_some()
    }
}

// ── App impl: refs screen ─────────────────────────────────────────────────────

impl App {
    /// Open the Refs screen on one of its three lists, with the sort, filter
    /// and selection it had the last time. The status line says where the
    /// repository stands.
    pub(crate) fn enter_refs(&mut self, group: RefGroup) {
        let main_setting = self.settings.resolved.main_branch.clone();
        match RefsState::load(&self.repo_path, main_setting.as_deref(), group) {
            Ok(state) => {
                self.status_message = Some(refs_status(&state, &self.repo_path));
                self.refs = Some(state);
                self.nav.push(Mode::Refs);
                self.sync_refs_side();
                self.recall_refs();
            }
            Err(e) => self.status_message = Some(format!("Error loading branches and tags: {e}")),
        }
    }

    /// Local branches, remote branches and tags each have their own `v`:
    /// the one screen behind the three takes that of the list it shows.
    /// Called when the screen opens and when it changes to another list.
    pub(crate) fn sync_refs_side(&mut self) {
        if let Some(refs) = self.refs.as_mut() {
            let shown = *self.side_panes.of_refs(refs.group);
            refs.show_side(shown);
        }
    }

    /// Context menu of the commit list: open the Refs screen on a branch or
    /// tag that points at the selected commit.
    pub(crate) fn show_refs_at_selected_commit(&mut self) {
        let Some(hash) = self.selected_commit().map(|commit| commit.hash.clone()) else {
            return;
        };
        // The first ref at the commit: a local branch before a remote one,
        // a remote one before a tag.
        let at_commit = |group| {
            git::list_refs(&self.repo_path)
                .unwrap_or_default()
                .into_iter()
                .find(|entry| entry.group == group && entry.hash == hash)
        };
        let Some(found) = [RefGroup::Local, RefGroup::Remote, RefGroup::Tag]
            .into_iter()
            .find_map(at_commit)
        else {
            self.status_message = Some("No branch or tag points at this commit.".into());
            return;
        };
        self.enter_refs(found.group);
        if let Some(refs) = self.refs.as_mut()
            && let Some(row) = refs
                .rows
                .iter()
                .position(|&index| refs.entries[index].full_name == found.full_name)
        {
            refs.select_row(row);
        }
    }

    /// The filter line of the Refs screen is being typed into: letters are
    /// text there, not keys (`h`, `q`, `D`).
    pub(crate) fn refs_filter_input(&self) -> bool {
        matches!(self.mode(), Mode::Refs)
            && (self.refs.as_ref())
                .is_some_and(|refs| refs.filter_input || refs.side.commit_filter_input)
    }

    /// The panes of commits and changes on screen: those of the Refs
    /// screen, those of the Repositories view, which show another
    /// repository with the same state, or those of the Compare view. What
    /// is shared by them (find, menus, filter of the commits) goes
    /// through here.
    pub(crate) fn side_refs(&self) -> Option<&RefsState> {
        match self.mode() {
            Mode::Refs => self.refs.as_ref(),
            Mode::Repos => self.repos.as_ref().map(|view| &view.side),
            Mode::Compare => self.compare.as_ref().map(|view| &view.side),
            _ => None,
        }
    }

    /// `side_refs`, to change it.
    pub(crate) fn side_refs_mut(&mut self) -> Option<&mut RefsState> {
        match self.mode() {
            Mode::Refs => self.refs.as_mut(),
            Mode::Repos => self.repos.as_mut().map(|view| &mut view.side),
            Mode::Compare => self.compare.as_mut().map(|view| &mut view.side),
            _ => None,
        }
    }

    /// `/` on the commits pane, and "Filter the commits" of its menu:
    /// type into the filter of the pane.
    pub(crate) fn open_commit_filter(&mut self) {
        if let Some(refs) = self.side_refs_mut() {
            refs.side.focus = RefsFocus::Commits;
            refs.side.commit_filter_input = true;
            refs.side.commit_filter_cursor = refs.side.commit_filter.chars().count();
        }
    }

    /// Once per main loop turn while the screen is open.
    pub(crate) fn maybe_poll_refs(&mut self) {
        // `tags_remote_check: false`: the remote is asked by `r` only.
        let ask_remote = self.settings.resolved.tags_remote_check != Some(false);
        if let Some(refs) = self.refs.as_mut() {
            refs.poll(&self.repo_path, ask_remote);
        }
    }

    /// Keys of the Refs screen. `true`: quit ghh.
    pub(crate) fn handle_refs(&mut self, key: KeyEvent) -> bool {
        let regions = self.refs_regions();
        let Some(refs) = self.refs.as_mut() else {
            self.nav.reset(Mode::Normal);
            return false;
        };
        // The filter is being typed: every key is text or ends the typing.
        if refs.filter_input {
            match key.code {
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return true,
                KeyCode::Enter => refs.filter_input = false,
                KeyCode::Esc => {
                    refs.filter_input = false;
                    refs.filter.clear();
                    refs.filter_cursor = 0;
                    refs.rebuild_rows();
                }
                KeyCode::Down => refs.select_by(1),
                KeyCode::Up => refs.select_by(-1),
                // The rest edits the line: arrows, Home, End, Delete, typing.
                _ => {
                    let edit = edit_line(&mut refs.filter, &mut refs.filter_cursor, key);
                    if edit == LineEdit::Changed {
                        refs.rebuild_rows();
                    }
                }
            }
            return false;
        }
        // The same for the filter of the commits pane.
        if refs.side.commit_filter_input {
            if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
                return true;
            }
            refs.type_commit_filter(key);
            return false;
        }
        // The keys every view shares (digits, arrows, U, f, F, -).
        if self.handle_view_key(key) {
            return false;
        }
        let files_pct = self.splits.files_pct;
        let Some(refs) = self.refs.as_mut() else {
            return false;
        };
        // The side panes are there when shown and the terminal is wide enough.
        let side = regions.filter(|(_, commits, _, _)| commits.width > 0);
        if side.is_none() {
            refs.side.focus = RefsFocus::List;
        }
        let page_of = |rect| crate::app::layout::pane_page_step(rect) as isize;
        // The Files column and the patch inside the Changes pane.
        let split = side.map(|(_, _, changes, _)| crate::app::layout::files_split(changes, files_pct));
        let page = match (refs.side.focus, regions) {
            (RefsFocus::List, Some((list, ..))) => page_of(list),
            (RefsFocus::Commits, Some((_, commits, ..))) => page_of(commits),
            (RefsFocus::Files, _) => split.map_or(10, |(files, _)| page_of(files)),
            (RefsFocus::Changes, _) => split.map_or(10, |(_, patch)| page_of(patch)),
            _ => 10,
        };
        // One rule in every view: j/k, PgUp/PgDn, p/P, g/G and Home/End
        // drive the pane that has the focus.
        let step = |refs: &mut RefsState, delta: isize| match refs.side.focus {
            RefsFocus::List => refs.select_by(delta),
            RefsFocus::Commits => refs.select_commit_by(delta),
            RefsFocus::Files => refs.move_file_by(delta),
            RefsFocus::Changes => refs.scroll_changes(delta),
        };
        match key.code {
            KeyCode::Char('q') => return true,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return true,
            // Esc goes back one step at a time: focus to the list, then the
            // filter off, then out of the screen.
            KeyCode::Esc | KeyCode::Backspace => {
                if refs.side.focus == RefsFocus::Commits && !refs.side.commit_filter.is_empty() {
                    refs.side.commit_filter.clear();
                    refs.side.selected = 0;
                } else if refs.side.focus != RefsFocus::List {
                    refs.side.focus = RefsFocus::List;
                } else if !refs.filter.is_empty() {
                    refs.filter.clear();
                    refs.rebuild_rows();
                } else {
                    self.remember_refs();
                    self.refs = None;
                    self.nav.pop();
                    self.status_message = None;
                    self.resume_compare();
                }
            }
            KeyCode::Char('v') => {
                let shown = self.side_panes.of_refs(refs.group);
                *shown = !*shown;
                refs.show_side(*shown);
            }
            KeyCode::Tab | KeyCode::BackTab if side.is_some() => {
                let order = [
                    RefsFocus::List,
                    RefsFocus::Commits,
                    RefsFocus::Files,
                    RefsFocus::Changes,
                ];
                let at = order.iter().position(|f| *f == refs.side.focus).unwrap_or(0);
                // Among four panes, three forward is one back (BackTab).
                let to = if key.code == KeyCode::Tab { at + 1 } else { at + 3 };
                refs.side.focus = order[to % 4];
            }
            KeyCode::Down | KeyCode::Char('j') => step(refs, 1),
            KeyCode::Up | KeyCode::Char('k') => step(refs, -1),
            KeyCode::PageDown | KeyCode::Char('p') => step(refs, page),
            KeyCode::PageUp | KeyCode::Char('P') => step(refs, -page),
            KeyCode::Home | KeyCode::Char('g') => step(refs, isize::MIN),
            KeyCode::End | KeyCode::Char('G') => step(refs, isize::MAX),
            KeyCode::Char('/') if refs.side.focus == RefsFocus::Commits => self.open_commit_filter(),
            KeyCode::Char('/') => {
                refs.filter_input = true;
                refs.filter_cursor = refs.filter.chars().count();
                refs.side.focus = RefsFocus::List;
            }
            KeyCode::Char('O') => {
                refs.sort = refs.sort.next();
                refs.rebuild_rows();
                self.status_message = Some(format!("Sorted by: {}.", refs.sort.label()));
            }
            KeyCode::Char('y') => {
                if let Some(name) = refs.selected().map(|entry| entry.name.clone()) {
                    let copied = self.write_clipboard_text(&name);
                    self.status_message = Some(if copied {
                        format!("Copied: {name}")
                    } else {
                        "Clipboard unavailable.".into()
                    });
                }
            }
            KeyCode::Char('r') => {
                refs.ask_remote_tags_again();
                self.reload_refs();
                // Asked by hand: also when the setting says not to ask.
                if let Some(refs) = self.refs.as_mut()
                    && refs.group == RefGroup::Tag
                {
                    refs.spawn_remote_tags(&self.repo_path);
                }
                self.status_message = Some("Branches and tags reloaded.".into());
            }
            // The actions on the selected ref: `ref_actions.rs`, `remote_actions.rs`.
            KeyCode::Enter => self.switch_to_selected_ref(),
            KeyCode::Char('B') => self.ask_new_branch(),
            KeyCode::Char('T') => self.ask_new_tag(),
            KeyCode::Char('R') => self.ask_rename_branch(),
            KeyCode::Char('d') => self.ask_delete_branch(),
            KeyCode::Char('^') => self.ask_upstream(),
            KeyCode::Char('|') => self.compare_key(),
            KeyCode::Char('w') => self.ask_push(),
            KeyCode::Char('X') => self.ask_delete_on_remote(),
            KeyCode::Char('c') => self.ask_pick(),
            KeyCode::Char('M') => self.ask_merge_or_rebase(),
            // Not while a commit or its diff has the keys: what it would
            // pin is not what is looked at.
            KeyCode::Char(' ') if refs.side.focus == RefsFocus::List => self.toggle_pin(),
            // The menu of the pane that has the keys: of the commit
            // selected in the commits pane, else of the ref (the Files
            // column and the patch have their own, taken before this).
            KeyCode::Char('.') => match (refs.side.focus, regions) {
                (RefsFocus::Commits, Some((_, commits, ..))) => {
                    self.open_pane_commit_menu(commits.x.saturating_add(1), commits.y.saturating_add(1))
                }
                (_, Some((list, ..))) => self.open_ref_menu(list.x.saturating_add(1), list.y.saturating_add(1)),
                _ => {}
            },
            _ => {}
        }
        false
    }

    /// The menu of the ref under the cursor, at cell (`x`, `y`): every
    /// entry is a key of the list; the ones the kind of ref has no use
    /// for are left out.
    pub(crate) fn open_ref_menu(&mut self, x: u16, y: u16) {
        use crate::app::models::ContextMenuAction as Entry;
        let Some(entry) = self.refs.as_ref().and_then(|refs| refs.selected()) else {
            self.status_message = Some("Nothing selected.".into());
            return;
        };
        // Something is marked to compare: only what is about the mark.
        if self.compare_mark.is_some() {
            return self.open_context_menu(x, y, self.compare_actions());
        }
        let (local, remote, tag) = (
            entry.group == RefGroup::Local,
            entry.group == RefGroup::Remote,
            entry.group == RefGroup::Tag,
        );
        let pin = match self.refs.as_ref() {
            Some(refs) if refs.always_pinned(entry).is_none() => {
                Some(if refs.is_pinned(entry) { "Unpin  Space" } else { "Pin to the top  Space" })
            }
            _ => None,
        };
        let mut actions = vec![Entry::key("Copy name  y", KeyCode::Char('y'), "copy"), Entry::CopyDetails];
        if let Some(label) = pin {
            actions.push(Entry::key(label, KeyCode::Char(' '), "list"));
        }
        actions.extend(self.web_entries());
        if !(local && entry.is_head) {
            actions.push(Entry::key(
                if tag { "Switch to this tag (detached)\u{2026}  Enter" } else { "Switch to this branch  Enter" },
                KeyCode::Enter,
                "apply",
            ));
        }
        actions.extend([
            Entry::key("New branch here\u{2026}  B", KeyCode::Char('B'), "create"),
            Entry::key("New tag here\u{2026}  T", KeyCode::Char('T'), "create"),
        ]);
        if !remote {
            actions.push(Entry::key("Rename\u{2026}  R", KeyCode::Char('R'), "create"));
        }
        if !(local && entry.is_head) {
            actions.push(Entry::key("Merge or rebase\u{2026}  M", KeyCode::Char('M'), "combine"));
        }
        if local {
            actions.push(Entry::key("Set or drop the upstream\u{2026}  ^", KeyCode::Char('^'), "remote"));
        }
        if !remote {
            actions.push(Entry::key("Push\u{2026}  w", KeyCode::Char('w'), "remote"));
        }
        actions.extend(self.compare_actions());
        actions.extend([
            Entry::danger_key("Delete\u{2026}  d", KeyCode::Char('d'), "deletes"),
            Entry::danger_key("Delete on the remote\u{2026}  X", KeyCode::Char('X'), "deletes"),
        ]);
        self.open_context_menu(x, y, actions);
    }

    /// Read the lists again; group, filter, sort and the cursor's ref stay.
    pub(crate) fn reload_refs(&mut self) {
        let Some(old) = self.refs.take() else {
            return;
        };
        let main_setting = self.settings.resolved.main_branch.clone();
        match RefsState::load(&self.repo_path, main_setting.as_deref(), old.group) {
            Ok(mut state) => {
                let keep = old.selected().map(|entry| entry.full_name.clone());
                state.sort = old.sort;
                state.filter = old.filter;
                // A reload reads what is here; what the remote said about
                // its tags stays until it is asked again.
                state.remote_tags = old.remote_tags;
                state.remote_tags_rx = old.remote_tags_rx;
                state.rebuild_rows();
                if let Some(row) = keep.and_then(|name| {
                    state
                        .rows
                        .iter()
                        .position(|&index| state.entries[index].full_name == name)
                }) {
                    state.select_row(row);
                    // The same ref: the pane and the commit the user was
                    // on stay too (a cherry-pick, then the next one).
                    state.side.focus = old.side.focus;
                    state.side.selected = old.side.selected;
                }
                state.side.hidden = old.side.hidden;
                state.side.commit_filter = old.side.commit_filter;
                self.refs = Some(state);
            }
            Err(e) => {
                self.status_message = Some(format!("Reload error: {e}"));
                self.refs = Some(old);
            }
        }
    }
}

/// "On main. Previous: topic." — where the repository stands.
fn refs_status(state: &RefsState, repo_path: &Path) -> String {
    let on = match state.entries.iter().find(|entry| entry.is_head) {
        Some(head) => format!("On {}.", head.name),
        // A branch without a commit is no ref, so no entry stands for it.
        None => match git::current_branch(repo_path) {
            Some(branch) => format!("On {branch}, no commits yet."),
            None => "Detached HEAD.".to_string(),
        },
    };
    match state.previous_branch() {
        Some(previous) => format!("{on} Previous: {previous}."),
        None => on,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ref for the tests; the one called `main` is the checked-out branch.
    fn entry(group: RefGroup, name: &str, updated: i64, author: &str) -> RefEntry {
        let prefix = match group {
            RefGroup::Local => "refs/heads/",
            RefGroup::Remote => "refs/remotes/",
            RefGroup::Tag => "refs/tags/",
        };
        RefEntry {
            group,
            name: name.into(),
            full_name: format!("{prefix}{name}"),
            hash: "0".repeat(40),
            updated,
            updated_text: "2026-11-25 23:29".into(),
            author: author.into(),
            subject: format!("work on {name}"),
            upstream: None,
            upstream_ahead_behind: None,
            upstream_gone: false,
            is_head: name == "main",
            annotated: false,
            worktree: None,
        }
    }

    /// A screen with four local branches, one remote branch and one tag, on
    /// the local list, sorted by update.
    pub(crate) fn state() -> RefsState {
        let mut state = RefsState {
            entries: vec![
                entry(RefGroup::Local, "fix/crash", 10, "Summer"),
                entry(RefGroup::Local, "main", 30, "Arunas"),
                entry(RefGroup::Local, "search", 20, "Ned"),
                entry(RefGroup::Local, "search-ui", 5, "Ned"),
                entry(RefGroup::Remote, "origin/main", 30, "Arunas"),
                entry(RefGroup::Tag, "v1", 1, "Arunas"),
            ],
            group: RefGroup::Local,
            sort: RefSort::Updated,
            filter: String::new(),
            filter_input: false,
            filter_cursor: 0,
            rows: Vec::new(),
            list_state: ListState::default(),
            main: Some("refs/heads/main".into()),
            pins: Pins::new(),
            merge: HashMap::new(),
            history: vec!["main".into(), "search-ui".into(), "gone-branch".into()],
            preview: Vec::new(),
            preview_for: None,
            preview_scroll: 0,
            side: RefsSide::default(),
            last_fetch: None,
            remote_tags: RemoteTags::NotAsked,
            merge_rx: None,
            remote_tags_rx: None,
            preview_rx: None,
            preview_limit: PREVIEW_COMMITS,
        };
        state.rebuild_rows();
        state.select_start();
        state
    }

    /// Short names of the rows, in the order shown.
    fn names(state: &RefsState) -> Vec<&str> {
        state
            .rows
            .iter()
            .map(|&index| state.entries[index].name.as_str())
            .collect()
    }

    #[test]
    fn rows_follow_group_and_sort() {
        let mut state = state();
        assert_eq!(names(&state), ["main", "search", "fix/crash", "search-ui"]);
        assert_eq!(state.selected().unwrap().name, "main", "starts on HEAD");
        state.sort = RefSort::Name;
        state.rebuild_rows();
        assert_eq!(names(&state), ["main", "fix/crash", "search", "search-ui"]);
        assert_eq!(
            state.selected().unwrap().name,
            "main",
            "cursor kept on its ref"
        );
        state.sort = RefSort::Recent;
        state.rebuild_rows();
        assert_eq!(names(&state), ["main", "search-ui", "search", "fix/crash"]);

        state.set_group(RefGroup::Tag);
        assert_eq!(names(&state), ["v1"]);
        assert_eq!(state.total_of(state.group), 1);
    }

    /// The main branches, then the pins, then the rest, each part in the
    /// order of the list; only the exact name is a main branch.
    #[test]
    fn main_and_pinned_refs_are_on_top_in_every_order() {
        let mut state = state();
        state.entries.extend([
            entry(RefGroup::Local, "master", 1, "Arunas"),
            entry(RefGroup::Local, "develop", 2, "Arunas"),
            entry(RefGroup::Local, "feature/main", 99, "Ned"),
            entry(RefGroup::Remote, "fork/main", 1, "Ned"),
            entry(RefGroup::Remote, "fork/develop", 2, "Ned"),
            entry(RefGroup::Remote, "origin/feature/main", 99, "Ned"),
            entry(RefGroup::Tag, "main", 0, "Ned"),
        ]);
        state.main = Some("refs/heads/develop".into());
        state.pins = ["refs/heads/search-ui".to_string(), "refs/heads/fix/crash".into()].into();
        for (sort, pinned) in [
            (RefSort::Updated, ["fix/crash", "search-ui"]),
            (RefSort::Name, ["fix/crash", "search-ui"]),
            (RefSort::Recent, ["search-ui", "fix/crash"]),
        ] {
            state.sort = sort;
            state.rebuild_rows();
            let shown = names(&state);
            assert_eq!(shown[..3], ["develop", "main", "master"], "{sort:?}");
            assert_eq!(shown[3..5], pinned, "{sort:?}");
            assert_eq!(shown.len(), 7);
        }
        state.sort = RefSort::Updated;
        state.filter = "search".into();
        state.rebuild_rows();
        assert_eq!(names(&state), ["search-ui", "search"], "the filter hides main too");
        state.filter.clear();

        state.set_group(RefGroup::Remote);
        assert_eq!(names(&state), ["fork/develop", "origin/main", "fork/main", "origin/feature/main"]);
        // Only a remote has the main branch: the same names.
        state.main = Some("refs/remotes/origin/develop".into());
        state.rebuild_rows();
        assert_eq!(names(&state)[0], "fork/develop");
        state.set_group(RefGroup::Tag);
        assert_eq!(names(&state), ["v1", "main"], "a tag is pinned by hand only");
    }

    #[test]
    fn filter_needs_every_word_in_name_author_or_subject() {
        let mut state = state();
        state.filter = "SEARCH ned".into();
        state.rebuild_rows();
        assert_eq!(names(&state), ["search", "search-ui"]);
        state.filter = "search ui".into();
        state.rebuild_rows();
        assert_eq!(names(&state), ["search-ui"]);
        state.filter = "nothing-like-this".into();
        state.rebuild_rows();
        assert!(state.rows.is_empty() && state.selected().is_none());
        state.filter.clear();
        state.rebuild_rows();
        assert_eq!(state.rows.len(), 4);
        assert!(state.selected().is_some());
    }

    #[test]
    fn selection_stops_at_both_ends() {
        let mut state = state();
        state.select_by(isize::MAX);
        assert_eq!(state.selected().unwrap().name, "search-ui");
        state.select_by(isize::MIN);
        assert_eq!(state.selected().unwrap().name, "main");
    }

    #[test]
    fn previous_branch_skips_the_current_and_deleted_ones() {
        let state = state();
        assert_eq!(state.previous_branch(), Some("search-ui"));
        assert_eq!(refs_status(&state, Path::new("")), "On main. Previous: search-ui.");
    }

    /// The commits of the selected branch have a cursor; the changes under
    /// them are those of the commit it is on. v hides both.
    #[test]
    fn commit_cursor_and_its_changes() {
        use crate::git::refs::testing::repo;
        let dir = repo("refs-side");
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        app.enter_refs(RefGroup::Local);
        let row = {
            let refs = app.refs.as_ref().unwrap();
            let at = |index: &usize| refs.entries[*index].name == "topic";
            refs.rows.iter().position(at).unwrap()
        };
        let refs = app.refs.as_mut().unwrap();
        refs.select_row(row);
        // Both panes are read in the background: wait for the cursor's commit.
        let read = |refs: &mut RefsState| -> String {
            for _ in 0..500 {
                refs.poll(&dir, true);
                let wanted = refs.preview.get(refs.side.selected).map(|c| &c.short_hash);
                if wanted.is_some() && wanted == refs.side.changes_for.as_ref() {
                    return refs.side.changes.join("\n");
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("changes never read");
        };
        let newest = read(refs);
        assert!(newest.contains("topic two") && newest.contains("+topic two"), "{newest}");
        // The Files column lists the files of that commit; one file,
        // so there is nothing to pick.
        assert_eq!(refs.side.files.files.len(), 1, "{:?}", refs.side.files.files);
        refs.move_file_by(1);
        assert_eq!(refs.side.files.only(), None);
        refs.select_commit_by(1);
        let older = read(refs);
        assert!(older.contains("topic one") && older.contains("+topic one"), "{older}");
        // The cursor stops at the last commit and the changes at their last line.
        refs.select_commit_by(isize::MAX);
        assert_eq!(refs.side.selected, refs.preview.len() - 1);
        refs.scroll_changes(isize::MAX);
        assert_eq!(refs.side.changes_scroll, refs.side.changes.len() - 1);
        // Another branch: back to its newest commit.
        refs.select_by(if row == 0 { 1 } else { -1 });
        assert_eq!(refs.side.selected, 0);

        // v hides the panes: nothing is read for them, the focus is the list.
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        app.handle_refs(key(KeyCode::Char('v')));
        let refs = app.refs.as_mut().unwrap();
        assert!(refs.side.hidden);
        refs.side.changes_for = None;
        refs.side.changes_rx = None;
        refs.poll(&dir, true);
        assert!(refs.side.changes_rx.is_none());
        app.handle_refs(key(KeyCode::Tab));
        assert_eq!(app.refs.as_ref().unwrap().side.focus, RefsFocus::List);
        app.handle_refs(key(KeyCode::Char('v')));
        assert!(!app.refs.as_ref().unwrap().side.hidden);
        // Tab walks list, commits, files, changes where the terminal has room
        // for the panes; Esc goes back to the list, not out of the screen.
        if app.refs_regions().is_some_and(|(_, commits, ..)| commits.width > 0) {
            let focus = |app: &App| app.refs.as_ref().unwrap().side.focus;
            app.handle_refs(key(KeyCode::Tab));
            assert_eq!(focus(&app), RefsFocus::Commits);
            app.handle_refs(key(KeyCode::Tab));
            assert_eq!(focus(&app), RefsFocus::Files);
            app.handle_refs(key(KeyCode::Tab));
            assert_eq!(focus(&app), RefsFocus::Changes);
            app.handle_refs(key(KeyCode::Esc));
            assert_eq!(focus(&app), RefsFocus::List);
            assert!(app.refs.is_some());
        }
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// `b` opens the screen on a real repository; typing into the filter
    /// types, also the letters that are keys elsewhere.
    #[test]
    fn filter_input_takes_letters_as_text() {
        let dir = std::env::temp_dir().join(format!("ghh-refs-keys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(dir.clone(), true);
        // Nothing is left behind in the temp folder: the app needs it
        // only to start.
        let _ = std::fs::remove_dir(&dir);
        app.refs = Some(state());
        app.nav.push(Mode::Refs);
        let key = |c: char| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        assert!(!app.refs_filter_input());
        app.handle_refs(key('/'));
        assert!(app.refs_filter_input());
        assert!(!app.can_open_help(), "h is a letter in the filter");
        for c in "qh".chars() {
            assert!(!app.handle_refs(key(c)), "q does not quit while typing");
        }
        assert_eq!(app.refs.as_ref().unwrap().filter, "qh");
        // The line has a cursor: arrows, Home, End and Delete edit the
        // text in place, the list follows, and the arrows change no view.
        let press = |app: &mut App, code| {
            app.handle_refs(KeyEvent::new(code, KeyModifiers::NONE));
        };
        for code in [KeyCode::Backspace, KeyCode::Backspace] {
            press(&mut app, code);
        }
        for c in "serch".chars() {
            app.handle_refs(key(c));
        }
        for _ in 0..3 {
            press(&mut app, KeyCode::Left);
        }
        app.handle_refs(key('a'));
        let refs = app.refs.as_ref().unwrap();
        assert_eq!((refs.filter.as_str(), refs.filter_cursor), ("search", 3));
        assert_eq!(refs.rows.len(), 2, "feature/search, search-ui");
        assert!(matches!(app.mode(), Mode::Refs) && refs.group == RefGroup::Local);
        press(&mut app, KeyCode::Home);
        press(&mut app, KeyCode::Delete);
        press(&mut app, KeyCode::End);
        app.handle_refs(key('!'));
        let refs = app.refs.as_ref().unwrap();
        assert_eq!((refs.filter.as_str(), refs.filter_cursor), ("earch!", 6));
        assert_eq!(refs.rows.len(), 0);
        // Kept with Enter, / goes on at its end; pasted text lands at the cursor.
        press(&mut app, KeyCode::Enter);
        app.handle_refs(key('/'));
        assert_eq!(app.refs.as_ref().unwrap().filter_cursor, 6);
        press(&mut app, KeyCode::Home);
        assert!(app.can_paste_here());
        app.handle_paste("s\n".into());
        press(&mut app, KeyCode::End);
        press(&mut app, KeyCode::Backspace);
        let refs = app.refs.as_ref().unwrap();
        assert_eq!((refs.filter.as_str(), refs.rows.len()), ("search", 2));

        app.handle_refs(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        let refs = app.refs.as_ref().unwrap();
        assert!(refs.filter.is_empty() && !refs.filter_input);
        assert_eq!(refs.rows.len(), 4);

        // Esc with nothing to clear leaves the screen.
        app.handle_refs(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.refs.is_none() && matches!(app.mode(), Mode::Normal));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ── The keys of the screen, on a real repository ────────────────────

    use crate::git::refs::testing::{commit, repo, run};
    use ratatui::layout::Rect;
    use std::path::PathBuf;

    /// The test repository (main checked out, topic, done; origin/main,
    /// origin/topic; v1, v2), the commit list on screen.
    fn app(name: &str) -> (App, PathBuf) {
        let dir = repo(name);
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        (app, dir)
    }

    fn press(app: &mut App, code: KeyCode) -> bool {
        app.process_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            press(app, KeyCode::Char(c));
        }
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    fn status(app: &App) -> &str {
        app.status_message.as_deref().unwrap_or("")
    }

    fn refs(app: &App) -> &RefsState {
        app.refs.as_ref().expect("the Refs screen is open")
    }

    /// Short name of the ref under the cursor.
    fn cursor(app: &App) -> String {
        refs(app).selected().map(|entry| entry.name.clone()).unwrap_or_default()
    }

    /// Put the cursor on `name` with the keys.
    fn go_to(app: &mut App, name: &str) {
        press(app, KeyCode::Char('g'));
        for _ in 0..refs(app).rows.len() {
            if cursor(app) == name {
                return;
            }
            press(app, KeyCode::Char('j'));
        }
        panic!("{name} is not in the list");
    }

    /// `b` opens the local branches with the cursor on the checked-out
    /// one, `t` the tags; the status line says where the repository
    /// stands; Esc goes back to the commit list.
    #[test]
    fn b_and_t_open_the_screen_and_the_status_says_where_one_is() {
        let (mut app, dir) = app("refs-open");
        press(&mut app, KeyCode::Char('b'));
        assert!(matches!(app.mode(), Mode::Refs));
        assert_eq!((refs(&app).group, cursor(&app).as_str()), (RefGroup::Local, "main"));
        assert_eq!(status(&app), "On main. Previous: topic.");
        assert_eq!(names(refs(&app)).len(), 3);
        assert_eq!(refs(&app).main.as_deref(), Some("refs/heads/main"));
        press(&mut app, KeyCode::Esc);
        assert!(app.refs.is_none() && matches!(app.mode(), Mode::Normal));
        // What the branches view said went with it; the commit list has
        // the line it had before.
        assert_eq!(app.status_message.as_deref(), Some("Loading initial history..."));

        press(&mut app, KeyCode::Char('t'));
        assert_eq!(refs(&app).group, RefGroup::Tag);
        assert_eq!(names(refs(&app)).len(), 2);
        assert!(["v1", "v2"].contains(&cursor(&app).as_str()), "the first row");
        assert_eq!(refs(&app).list_state.selected(), Some(0));
        // Backspace leaves as Esc does.
        press(&mut app, KeyCode::Backspace);
        assert!(app.refs.is_none() && matches!(app.mode(), Mode::Normal));

        // On no branch: said, and no row is the checked-out one.
        run(&dir, &["checkout", "-q", "--detach"]);
        press(&mut app, KeyCode::Char('b'));
        assert!(status(&app).starts_with("Detached HEAD."), "{}", status(&app));
        assert!(refs(&app).entries.iter().all(|entry| !entry.is_head));
        assert!(refs(&app).selected().is_some());
        assert!(press(&mut app, KeyCode::Char('q')), "q quits");
        cleanup(&dir);
    }

    /// `2` (local, again: remote) and `3` (tags) change the list inside
    /// the one screen. A list seen
    /// for the first time starts on the checked-out branch where it has
    /// it, else on the first row; one seen before has the cursor where it
    /// was left.
    #[test]
    fn digits_change_the_list_shown_and_each_list_keeps_its_cursor() {
        let (mut app, dir) = app("refs-groups");
        press(&mut app, KeyCode::Char('2'));
        assert_eq!(cursor(&app), "main", "the checked-out branch");
        go_to(&mut app, "topic");
        press(&mut app, KeyCode::Char('2'));
        assert!(matches!(app.mode(), Mode::Refs));
        assert_eq!(refs(&app).group, RefGroup::Remote);
        let mut remote = names(refs(&app));
        remote.sort_unstable();
        assert_eq!(remote, ["origin/main", "origin/topic"]);
        assert_eq!(refs(&app).list_state.selected(), Some(0), "starts at the top");
        assert_eq!(refs(&app).total_of(refs(&app).group), 2);
        press(&mut app, KeyCode::Char('j'));
        let remote_cursor = cursor(&app);
        press(&mut app, KeyCode::Char('3'));
        assert_eq!(refs(&app).group, RefGroup::Tag);
        assert_eq!(refs(&app).list_state.selected(), Some(0));
        press(&mut app, KeyCode::Char('2'));
        assert_eq!((refs(&app).group, cursor(&app).as_str()), (RefGroup::Local, "topic"));
        press(&mut app, KeyCode::Char('2'));
        assert_eq!((refs(&app).group, cursor(&app)), (RefGroup::Remote, remote_cursor), "as it was left");
        cleanup(&dir);
    }

    /// `2` and `b` pressed in Branches go to its other half; from another
    /// view, the tags too, they open Local whichever half was shown last.
    /// The arrows walk through both halves.
    #[test]
    fn the_key_of_branches_goes_to_its_other_half() {
        let (mut app, dir) = app("refs-halves");
        let group = |app: &App| app.refs.as_ref().map(|refs| refs.group);
        for (key, half) in [('2', RefGroup::Local), ('2', RefGroup::Remote), ('b', RefGroup::Local), ('b', RefGroup::Remote)] {
            press(&mut app, KeyCode::Char(key));
            assert_eq!(group(&app), Some(half), "{key}");
        }
        assert_eq!(app.capture_session().view, 3, "a session names the half");
        for key in ['2', 'b'] {
            press(&mut app, KeyCode::Char('1'));
            assert_eq!(group(&app), None);
            press(&mut app, KeyCode::Char(key));
            assert_eq!(group(&app), Some(RefGroup::Local), "{key} from the list");
            press(&mut app, KeyCode::Char(key));
            assert_eq!(group(&app), Some(RefGroup::Remote), "{key} again");
            press(&mut app, KeyCode::Esc);
            press(&mut app, KeyCode::Char(key));
            assert_eq!(group(&app), Some(RefGroup::Local), "{key} after Esc in remote");
            press(&mut app, KeyCode::Char(key));
        }
        press(&mut app, KeyCode::Char('3'));
        assert_eq!(group(&app), Some(RefGroup::Tag));
        press(&mut app, KeyCode::Char('2'));
        assert_eq!(group(&app), Some(RefGroup::Local), "from the tags");

        press(&mut app, KeyCode::Char('1'));
        for (arrow, half) in [
            (KeyCode::Right, Some(RefGroup::Local)),
            (KeyCode::Right, Some(RefGroup::Remote)),
            (KeyCode::Right, Some(RefGroup::Tag)),
            (KeyCode::Left, Some(RefGroup::Remote)),
            (KeyCode::Left, Some(RefGroup::Local)),
            (KeyCode::Left, None),
        ] {
            press(&mut app, arrow);
            assert_eq!(group(&app), half, "{arrow:?}");
        }
        cleanup(&dir);
    }

    /// The title of the list names both halves, the one shown in brackets,
    /// with their counts. A pane too narrow for it keeps the names.
    #[test]
    fn the_title_names_both_halves_and_drops_the_counts_when_narrow() {
        let (mut app, dir) = app("refs-title");
        press(&mut app, KeyCode::Char('2'));
        let title = refs(&app).list_title(100);
        assert_eq!(title.names.as_ref().unwrap(), &["[Local 3]".to_string(), "Remote 2".to_string()]);
        assert_eq!(title.zones(), Some([(2, 11), (13, 21)]));
        assert_eq!((title.label, title.rest.as_str()), ("Local branches", " \u{b7} sort: updated "));
        // Narrower: first without the counts, then without the label too.
        let narrow = refs(&app).list_title(54);
        assert_eq!(narrow.names.as_ref().unwrap(), &["[Local]".to_string(), "Remote".to_string()]);
        assert_eq!(narrow.label, "Local branches");
        assert_eq!(narrow.zones(), Some([(2, 9), (11, 17)]));
        let narrower = refs(&app).list_title(40);
        assert_eq!(narrower.names.as_ref().unwrap(), &["[Local]".to_string(), "Remote".to_string()]);
        assert_eq!(narrower.label, "");

        press(&mut app, KeyCode::Char('2'));
        press(&mut app, KeyCode::Char('/'));
        type_text(&mut app, "topic");
        // The longest title there is: names, label, filter, sort, fetch.
        let title = refs(&app).list_title(120);
        assert_eq!(title.names.as_ref().unwrap(), &["Local 3".to_string(), "[Remote 1 of 2]".to_string()]);
        assert_eq!(title.label, "Remote branches");
        assert!(title.rest.starts_with(" \u{b7} filter: topic \u{b7} sort: "), "{}", title.rest);
        press(&mut app, KeyCode::Esc);

        press(&mut app, KeyCode::Char('3'));
        let tags = refs(&app).list_title(100);
        assert!(tags.names.is_none() && tags.zones().is_none() && tags.label.is_empty());
        assert!(tags.rest.starts_with(" Tags (2) \u{b7} sort: "), "{}", tags.rest);
        cleanup(&dir);
    }

    /// `o` goes through the three orders, says which one it is, and the
    /// cursor stays on its ref.
    #[test]
    fn o_changes_the_order_and_keeps_the_cursor_on_its_ref() {
        let (mut app, dir) = app("refs-sort");
        press(&mut app, KeyCode::Char('b'));
        assert_eq!(refs(&app).sort, RefSort::Updated);
        go_to(&mut app, "topic");

        press(&mut app, KeyCode::Char('O'));
        assert_eq!(status(&app), "Sorted by: name.");
        assert_eq!(names(refs(&app)), ["main", "done", "topic"]);
        assert_eq!(cursor(&app), "topic");
        press(&mut app, KeyCode::Char('O'));
        assert_eq!(status(&app), "Sorted by: recently checked out.");
        // repo(): main -> topic -> main; done was never checked out.
        assert_eq!(names(refs(&app)), ["main", "topic", "done"]);
        assert_eq!(cursor(&app), "topic");
        press(&mut app, KeyCode::Char('O'));
        assert_eq!(status(&app), "Sorted by: updated.");
        assert_eq!((refs(&app).sort, cursor(&app).as_str()), (RefSort::Updated, "topic"));
        cleanup(&dir);
    }

    /// The moving keys of the list: one row, to the ends, a page; the
    /// cursor stops at the first and the last ref.
    #[test]
    fn the_moving_keys_stop_at_both_ends_of_the_list() {
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 160, 40))));
        let (mut app, dir) = app("refs-move");
        for n in 0..30 {
            run(&dir, &["branch", &format!("many/{n:02}"), "main"]);
        }
        press(&mut app, KeyCode::Char('b'));
        let row = |app: &App| refs(app).list_state.selected().unwrap();
        let last = refs(&app).rows.len() - 1;
        assert_eq!(last, 32);

        press(&mut app, KeyCode::Char('g'));
        assert_eq!(row(&app), 0);
        press(&mut app, KeyCode::Char('k'));
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::PageUp);
        assert_eq!(row(&app), 0, "stops at the first ref");
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Down);
        assert_eq!(row(&app), 2);
        press(&mut app, KeyCode::PageDown);
        let page = row(&app) - 2;
        assert!(page > 2 && page < last, "a page, not a row and not the list: {page}");
        press(&mut app, KeyCode::Char('P'));
        assert_eq!(row(&app), 2, "P is PgUp");
        press(&mut app, KeyCode::Char('p'));
        assert_eq!(row(&app), 2 + page, "p is PgDn");
        press(&mut app, KeyCode::Char('G'));
        assert_eq!(row(&app), last);
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::PageDown);
        assert_eq!(row(&app), last, "stops at the last ref");
        press(&mut app, KeyCode::Home);
        assert_eq!(row(&app), 0);
        press(&mut app, KeyCode::End);
        assert_eq!(row(&app), last);
        cleanup(&dir);
    }

    /// The filter through the keys: it narrows with each letter; the
    /// arrows still move in the narrowed list; Enter keeps it and gives
    /// the keys back; a reload keeps it; Esc clears it, and only the
    /// next Esc leaves the screen.
    #[test]
    fn a_kept_filter_stays_until_esc_clears_it() {
        let (mut app, dir) = app("refs-filter-keys");
        run(&dir, &["branch", "topic-two", "topic"]);
        press(&mut app, KeyCode::Char('b'));
        assert_eq!(refs(&app).rows.len(), 4);

        press(&mut app, KeyCode::Char('/'));
        type_text(&mut app, "TOP");
        assert_eq!(refs(&app).rows.len(), 2, "case does not matter");
        assert_eq!(refs(&app).total_of(refs(&app).group), 4, "of 4");
        press(&mut app, KeyCode::Up);
        let first = cursor(&app);
        assert_eq!(refs(&app).list_state.selected(), Some(0));
        press(&mut app, KeyCode::Down);
        assert_ne!(cursor(&app), first, "the arrows move while typing");
        assert_eq!(refs(&app).list_state.selected(), Some(1));
        assert_eq!(refs(&app).filter, "TOP", "and are not text");
        type_text(&mut app, " -two");
        assert_eq!(names(refs(&app)), ["topic-two"], "every word must be there");
        for _ in 0.." -two".len() {
            press(&mut app, KeyCode::Backspace);
        }
        assert_eq!(refs(&app).rows.len(), 2, "wider again with each letter taken");

        press(&mut app, KeyCode::Enter);
        assert!(!refs(&app).filter_input && !app.refs_filter_input());
        assert_eq!(refs(&app).filter.trim(), "TOP");
        // Letters are keys again: j moves, o sorts, the filter stays.
        press(&mut app, KeyCode::Char('g'));
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(refs(&app).list_state.selected(), Some(1));
        press(&mut app, KeyCode::Char('O'));
        assert_eq!(refs(&app).rows.len(), 2);
        press(&mut app, KeyCode::Char('r'));
        assert_eq!(status(&app), "Branches and tags reloaded.");
        assert_eq!((refs(&app).filter.trim(), refs(&app).rows.len()), ("TOP", 2));
        assert_eq!(refs(&app).sort, RefSort::Name, "the order is kept too");

        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Refs), "the first Esc clears the filter");
        assert!(refs(&app).filter.is_empty());
        assert_eq!(refs(&app).rows.len(), 4);
        press(&mut app, KeyCode::Esc);
        assert!(app.refs.is_none() && matches!(app.mode(), Mode::Normal));
        cleanup(&dir);
    }

    /// `r` shows what changed outside at once and keeps the cursor on its
    /// ref; a ref that is gone leaves the cursor on a row that exists.
    #[test]
    fn r_reads_the_lists_again_and_keeps_the_cursor_on_its_ref() {
        let (mut app, dir) = app("refs-reload");
        press(&mut app, KeyCode::Char('b'));
        go_to(&mut app, "topic");
        run(&dir, &["branch", "aaa-outside", "main"]);
        run(&dir, &["tag", "v9"]);
        press(&mut app, KeyCode::Char('r'));
        assert_eq!(status(&app), "Branches and tags reloaded.");
        assert!(names(refs(&app)).contains(&"aaa-outside"));
        assert!(refs(&app).entries.iter().any(|entry| entry.name == "v9"));
        assert_eq!(cursor(&app), "topic");

        run(&dir, &["branch", "-q", "-D", "topic"]);
        press(&mut app, KeyCode::Char('r'));
        assert!(!names(refs(&app)).contains(&"topic"));
        assert!(refs(&app).selected().is_some(), "on a row that is there");
        cleanup(&dir);
    }

    /// `/` on the commits pane filters the commits of the branch, read
    /// from its whole history; on the list it stays the filter of the refs.
    #[test]
    fn slash_on_the_commits_filters_them() {
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 160, 40))));
        let (mut app, dir) = app("refs-commit-filter");
        press(&mut app, KeyCode::Char('b'));
        go_to(&mut app, "topic");
        // The pane shows what was read for the ref and the filter of now.
        let settle = |app: &mut App| {
            for _ in 0..500 {
                app.maybe_poll_refs();
                let refs = refs(app);
                if refs.preview_for.as_deref() == Some("refs/heads/topic")
                    && refs.side.preview_filter == refs.side.commit_filter
                    && !refs.preview_reading()
                {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("the commits were not read");
        };
        settle(&mut app);
        assert_eq!(refs(&app).preview.len(), 3);

        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Char('/'));
        assert!(app.refs_filter_input() && !refs(&app).filter_input);
        // Letters are text: `q` does not quit, `c` does not pick.
        for letter in "c q ONE".chars() {
            assert!(!press(&mut app, KeyCode::Char(letter)));
        }
        assert_eq!(refs(&app).side.commit_filter, "c q ONE");
        for _ in 0..7 {
            press(&mut app, KeyCode::Backspace);
        }
        for letter in "ONE".chars() {
            press(&mut app, KeyCode::Char(letter));
        }
        settle(&mut app);
        let subjects = |app: &App| -> Vec<String> {
            refs(app).preview.iter().map(|commit| commit.subject.clone()).collect()
        };
        assert_eq!(subjects(&app), ["topic one"]);
        assert_eq!(refs(&app).side.selected, 0, "the cursor is on the first match");
        // Enter keeps the filter and gives the keys back to the pane.
        press(&mut app, KeyCode::Enter);
        assert!(!app.refs_filter_input());
        assert_eq!(refs(&app).side.focus, RefsFocus::Commits);
        press(&mut app, KeyCode::Char('c'));
        assert!(matches!(app.mode(), Mode::Confirm(..)), "c asks about the commit found");
        press(&mut app, KeyCode::Esc);

        // Another branch: the same text filters that one.
        press(&mut app, KeyCode::Esc);
        assert_eq!(refs(&app).side.commit_filter, "", "Esc on the pane drops the filter first");
        press(&mut app, KeyCode::Char('/'));
        press(&mut app, KeyCode::Char('z'));
        settle(&mut app);
        assert!(subjects(&app).is_empty());
        // Esc while typing clears it.
        press(&mut app, KeyCode::Esc);
        settle(&mut app);
        assert_eq!(subjects(&app).len(), 3);
        // Esc again: back to the list, where `/` is the filter of the refs.
        press(&mut app, KeyCode::Esc);
        assert_eq!(refs(&app).side.focus, RefsFocus::List);
        press(&mut app, KeyCode::Char('/'));
        assert!(refs(&app).filter_input && !refs(&app).side.commit_filter_input);
        cleanup(&dir);
    }

    /// Tab walks list, commits, files and changes where the terminal is wide
    /// enough for them, and the moving keys go to the pane that has the
    /// focus; on a narrow terminal there is only the list.
    #[test]
    fn tab_moves_the_focus_and_the_keys_follow_it() {
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 160, 40))));
        let (mut app, dir) = app("refs-focus");
        press(&mut app, KeyCode::Char('b'));
        go_to(&mut app, "topic");
        // The commits of topic are read in the background.
        for _ in 0..500 {
            app.maybe_poll_refs();
            if refs(&app).preview_for.as_deref() == Some("refs/heads/topic") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(refs(&app).preview.len(), 3, "topic two, topic one, root");
        let state = |app: &App| {
            let refs = refs(app);
            (refs.side.focus, refs.list_state.selected().unwrap(), refs.side.selected, refs.side.changes_scroll)
        };
        let row = state(&app).1;

        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(state(&app), (RefsFocus::Commits, row, 1, 0), "the commit cursor moved");
        press(&mut app, KeyCode::Char('G'));
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(state(&app).2, 2, "stops at the last commit");
        press(&mut app, KeyCode::Char('g'));
        assert_eq!(state(&app).2, 0);

        app.refs.as_mut().unwrap().side.changes = (0..50).map(|n| format!("line {n}")).collect();
        press(&mut app, KeyCode::Tab);
        assert_eq!(state(&app).0, RefsFocus::Files);
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Down);
        assert_eq!(state(&app), (RefsFocus::Changes, row, 0, 2), "the changes scrolled");
        press(&mut app, KeyCode::End);
        assert_eq!(state(&app).3, 49, "stops at the last line");
        press(&mut app, KeyCode::Tab);
        assert_eq!(state(&app).0, RefsFocus::List, "around");
        press(&mut app, KeyCode::BackTab);
        assert_eq!(state(&app).0, RefsFocus::Changes);
        press(&mut app, KeyCode::BackTab);
        assert_eq!(state(&app).0, RefsFocus::Files);
        press(&mut app, KeyCode::BackTab);
        assert_eq!(state(&app).0, RefsFocus::Commits);
        // On the commits `/` is their own filter; from the files or the
        // changes it is typed for the list.
        press(&mut app, KeyCode::Char('/'));
        assert_eq!(state(&app).0, RefsFocus::Commits);
        assert!(refs(&app).side.commit_filter_input);
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Char('/'));
        assert_eq!(state(&app).0, RefsFocus::List);
        assert!(refs(&app).filter_input);
        press(&mut app, KeyCode::Esc);

        // Narrow: no side panes, so nothing to focus.
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 90, 40))));
        press(&mut app, KeyCode::Tab);
        assert_eq!(state(&app).0, RefsFocus::List);
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(state(&app).2, 0, "j moved in the list");
        cleanup(&dir);
    }

    /// "Branches / tags at this commit" from the commit list: a commit
    /// only a remote branch points at opens the remote list on it; a
    /// commit no ref points at says so and opens nothing.
    #[test]
    fn refs_at_a_commit_open_the_list_that_has_one() {
        let (mut app, dir) = app("refs-at-commit");
        commit(&dir, "m.txt", "no ref here");
        commit(&dir, "m.txt", "the tip");
        // Every branch: "topic one" is not in the history of main.
        let commits = git::load_commits(&dir, git::CommitSort::default()).unwrap();
        let all = git::load_commits(&dir, app.commit_sort).unwrap();
        assert_eq!(commits.len(), all.len());
        app.replace_commits(all);
        let at = |app: &App, message: &str| {
            let found = app.commits.iter().position(|commit| commit.message == message);
            found.unwrap_or_else(|| panic!("{message} is not in the list"))
        };

        let none = at(&app, "no ref here");
        app.select_commit_idx(none);
        app.show_refs_at_selected_commit();
        assert!(matches!(app.mode(), Mode::Normal) && app.refs.is_none());
        assert_eq!(status(&app), "No branch or tag points at this commit.");

        let tip = at(&app, "the tip");
        app.select_commit_idx(tip);
        app.show_refs_at_selected_commit();
        assert_eq!((refs(&app).group, cursor(&app).as_str()), (RefGroup::Local, "main"));
        press(&mut app, KeyCode::Esc);

        // "main two": origin/main and the tag v2 point at it, no local branch.
        let pushed = at(&app, "main two");
        app.select_commit_idx(pushed);
        app.show_refs_at_selected_commit();
        assert_eq!(
            (refs(&app).group, cursor(&app).as_str()),
            (RefGroup::Remote, "origin/main"),
            "branches before tags"
        );
        cleanup(&dir);
    }

    /// A branch without a commit is no ref yet, so no row is HEAD. The
    /// status line still names the branch: HEAD is not detached.
    #[test]
    fn status_names_the_branch_that_has_no_commit_yet() {
        let (mut app, dir) = app("refs-unborn");
        run(&dir, &["checkout", "-q", "--orphan", "fresh"]);
        press(&mut app, KeyCode::Char('t'));
        assert!(status(&app).starts_with("On fresh, no commits yet."), "{}", status(&app));
        cleanup(&dir);
    }
}

//! The session of one repository: where the user was when ghh was closed,
//! put back on the next start. Written to `.git/ghh/session.json` — state
//! of this clone, not configuration.
//!
//! Restoring runs in two steps. At once: the view (but staging), the
//! search inputs, what the branches lists remember, the commit message
//! draft. When the history has loaded: the order of the list, collapsed
//! merges, the merge view, the last search, the selected commit, staging.
//! Whatever is gone by then (a rewritten commit, a deleted branch) falls
//! back to the default for that one thing. A file picked in a Files
//! column follows on its own, when its patch has been read
//! (`restore_picked_files`).

use crate::app::App;
use crate::app::features::ref_actions::{ChoiceAction, RefChoice, option};
use crate::app::features::refs::RefSort;
use crate::app::features::search::{FileAction, Inputs, SearchField};
use crate::app::models::Mode;
use crate::git::RefGroup;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The file format; another number is another program's file and is ignored.
const VERSION: u32 = 1;

/// What the branches and tags lists remember between two visits.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RefsMemo {
    /// `RefSort::label`.
    pub sort: String,
    /// The filter text; empty: none.
    pub filter: String,
    /// The filter of the commits pane; empty: none.
    pub commit_filter: String,
    /// Selected ref (full name) of each list.
    pub local: Option<String>,
    pub remote: Option<String>,
    pub tags: Option<String>,
}

impl RefsMemo {
    /// The remembered selection of one of the three lists.
    fn selected_of(&mut self, group: RefGroup) -> &mut Option<String> {
        match group {
            RefGroup::Local => &mut self.local,
            RefGroup::Remote => &mut self.remote,
            RefGroup::Tag => &mut self.tags,
        }
    }
}

/// The search popup as it was left: its inputs, and whether a search was
/// on.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchMemo {
    /// The input fields, in `SearchField::ALL` order.
    pub values: Vec<String>,
    /// Index into `FileAction::ALL`.
    pub file_action: usize,
    /// The file search looks at the whole history, not only the list.
    pub full_history: bool,
    /// A search had been run and had matches.
    pub executed: bool,
    /// The list showed the matches only (`z`).
    pub filter: bool,
    /// Which of the matches the cursor was on.
    pub match_pos: usize,
}

impl SearchMemo {
    /// The search of one view as the session keeps it. `result`: its
    /// matches, whether the filter was on, and the `n`/`N` position.
    fn of(
        values: &Inputs,
        file_action: FileAction,
        full_history: bool,
        result: (&[usize], bool, usize),
    ) -> Self {
        let (matches, filter, match_pos) = result;
        Self {
            values: values.to_vec(),
            file_action: (FileAction::ALL.iter())
                .position(|action| *action == file_action)
                .unwrap_or(0),
            full_history,
            executed: !matches.is_empty(),
            filter,
            match_pos,
        }
    }
}

/// A file picked in a Files column.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PickedFile {
    /// What the patch belongs to. Commit list: the hash of the commit, or
    /// the key of the uncommitted changes row. Stashes: the commit of the
    /// stash. Undo list: the id of the entry. Branches / Tags: the short
    /// hash of the commit in the commits pane.
    pub of: String,
    /// The path of the file after the change: the patch may list its
    /// files in another order by the next start.
    pub path: String,
}

/// The picks of a session read at start, each until its patch is read.
#[derive(Debug, Default)]
pub struct PendingPicks {
    /// The commit list's.
    commit: Option<PickedFile>,
    /// The one of the view ghh was closed in.
    view: Option<PickedFile>,
    /// Branches / Tags: the cursor of the commits pane was put on the
    /// commit of `view`. Found elsewhere after that, the user moved it.
    view_placed: bool,
}

/// Everything that is put back on the next start. Every field has a
/// default (`serde(default)`): a file written by an older ghh that lacks
/// one still reads.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    /// `VERSION` of the ghh that wrote it.
    pub version: u32,
    /// Which ghh saved this, and its how-manieth save: `<instance>:<n>`.
    /// Another ghh that started from an older stamp knows by it that
    /// someone saved in between. Compared for equality only.
    pub stamp: String,
    /// When it was saved, seconds since the epoch: shown, never compared.
    pub saved_at: u64,
    /// The numbered view on screen, 1-10.
    pub view: usize,
    /// Hash of the selected commit, and the first row the list showed.
    pub selected_commit: Option<String>,
    pub list_offset: usize,
    /// `CommitSort::label`.
    pub commit_order: String,
    /// Hashes of the merges that were collapsed, sorted.
    pub collapsed_merges: Vec<String>,
    /// Merge views the user was inside, outermost first.
    pub merge_views: Vec<String>,
    /// The search of the list each of those views was entered from, in
    /// the same order: every view has its own. Shorter than
    /// `merge_views` in a file of an older ghh; a view without one starts
    /// with the search of the list outside it.
    pub outer_searches: Vec<SearchMemo>,
    /// The search of the view the user was in.
    pub search: SearchMemo,
    pub refs: RefsMemo,
    /// Selected stash (its commit) and undo entry (its id).
    pub stash: Option<String>,
    pub undo: Option<String>,
    /// A commit message typed in staging and not committed.
    pub commit_draft: String,
    /// The file picked in the Files column of the commit list's diff.
    pub commit_file: Option<PickedFile>,
    /// The file picked in the Files column of the view ghh was closed
    /// in: Stashes, the Undo list, Branches / Tags.
    pub view_file: Option<PickedFile>,
}

impl Session {
    /// Something of the commit list is kept that a fresh list lacks: a
    /// merge view, a collapsed merge or a search with matches.
    pub(crate) fn has_views(&self) -> bool {
        !self.merge_views.is_empty() || !self.collapsed_merges.is_empty() || self.search.executed
    }

    /// Every commit hash that names a place in the commit list.
    pub(crate) fn list_hashes_mut(&mut self) -> impl Iterator<Item = &mut String> {
        (self.collapsed_merges.iter_mut())
            .chain(self.merge_views.iter_mut())
            .chain(self.selected_commit.iter_mut())
    }

    /// A file of ghh inside the git directory: `.git/ghh/<name>`. `None`
    /// outside a repository.
    fn named(repo: &Path, name: &str) -> Option<PathBuf> {
        let repository = git2::Repository::discover(repo).ok()?;
        Some(repository.path().join("ghh").join(name))
    }

    /// Where the session is written.
    fn file(repo: &Path) -> Option<PathBuf> {
        Self::named(repo, "session.json")
    }

    /// The session in `file`; `None` when there is none that this ghh can use.
    fn read(file: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(file).ok()?;
        // A file that does not read, or of another version, is no session.
        let session: Self = serde_json::from_str(&text).ok()?;
        (session.version == VERSION).then_some(session)
    }

    /// The session saved for this repository, if any.
    pub fn load(repo: &Path) -> Option<Self> {
        Self::read(&Self::file(repo)?)
    }

    /// The session that was replaced after a conflict (`--previous-session`).
    pub fn load_previous(repo: &Path) -> Option<Self> {
        Self::read(&Self::named(repo, "session.prev.json")?)
    }

    /// Write the session. A failure is logged, never shown: ghh is exiting.
    pub fn save(&self, repo: &Path) {
        if !crate::settings::saving() {
            return;
        }
        let Some(file) = Self::file(repo) else {
            return;
        };
        // Written beside the file and moved over it: another ghh on the
        // same repository that exits at the same moment, or reads while
        // this one writes, never sees half a file. The last one to exit
        // is the session the next start finds.
        let part = file.with_extension(format!("json.{}.part", std::process::id()));
        let written = file
            .parent()
            .map(std::fs::create_dir_all)
            .transpose()
            .ok()
            .and_then(|_| serde_json::to_string_pretty(self).ok())
            .map(|text| std::fs::write(&part, text).and_then(|()| std::fs::rename(&part, &file)));
        if !matches!(written, Some(Ok(()))) {
            let _ = std::fs::remove_file(&part);
            tracing::warn!("session not written to {}", file.display());
        }
    }
}

/// What a ghh that keeps a session knows about the one on disk.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionGuard {
    /// This ghh, unique among every start of it.
    pub instance: String,
    /// Stamp of the session that was on disk at start; `None`: none was.
    pub base: Option<String>,
    /// Saves made by this ghh.
    pub saves: u32,
    /// Answer to "another ghh saved in between": save this one (true) or
    /// keep the other; `None` while not asked.
    pub answer: Option<bool>,
}

/// How a guarded save ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionSave {
    /// Nobody saved in between: written.
    Written,
    /// Another's session was replaced (asked for, or by the setting); it
    /// is kept as the previous session.
    Replaced,
    /// Another's session stays; this one was not written.
    KeptOther,
    /// The lock was not obtained in time: not written.
    LockBusy,
}

/// The lock around "look at the session on disk, then write": a file
/// created exclusively, gone when this is dropped.
struct SessionLock(PathBuf);

impl SessionLock {
    /// A lock older than this was left by a ghh that died with it.
    const STALE: std::time::Duration = std::time::Duration::from_secs(10);
    /// Quitting waits this long for it at most.
    const WAIT: std::time::Duration = std::time::Duration::from_secs(1);

    /// Take the lock, waiting up to `WAIT` for another ghh to let go of it.
    /// `None`: not obtained — the caller does not write.
    fn take(repo: &Path) -> Option<Self> {
        let file = Session::named(repo, "session.lock")?;
        let _ = file.parent().map(std::fs::create_dir_all);
        let started = std::time::Instant::now();
        loop {
            let made = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&file);
            match made {
                Ok(mut lock) => {
                    use std::io::Write;
                    // Who holds it, for a person looking at the file; nothing reads it.
                    let _ = writeln!(lock, "{}", std::process::id());
                    return Some(Self(file));
                }
                // Windows refuses a name whose file is being deleted
                // ("access denied") until the last program has let go of it.
                Err(e) if matches!(e.kind(), std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied) => {
                    // Asked first on every turn: a lock that can be neither
                    // taken nor removed must not keep ghh from quitting.
                    if started.elapsed() > Self::WAIT {
                        return None;
                    }
                    // Held by another ghh, or left behind by one that died: an old
                    // lock is removed and taken on the next turn of the loop.
                    let stale = std::fs::metadata(&file)
                        .and_then(|meta| meta.modified())
                        .ok()
                        .and_then(|at| at.elapsed().ok())
                        .is_some_and(|age| age > Self::STALE);
                    if !(stale && std::fs::remove_file(&file).is_ok()) {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                }
                Err(_) => return None,
            }
        }
    }
}

impl Drop for SessionLock {
    /// Let go of the lock.
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl App {
    /// The branches screen is about to close: keep what it remembers.
    pub(crate) fn remember_refs(&mut self) {
        let Some(refs) = self.refs.as_ref() else {
            return;
        };
        let selected = refs.selected().map(|entry| entry.full_name.clone());
        let group = refs.group;
        self.refs_memo.sort = refs.sort.label().to_string();
        self.refs_memo.filter = refs.filter.clone();
        self.refs_memo.commit_filter = refs.side.commit_filter.clone();
        *self.refs_memo.selected_of(group) = selected;
    }

    /// The branches screen was opened: sort, filter and selection as they
    /// were left.
    pub(crate) fn recall_refs(&mut self) {
        let memo = self.refs_memo.clone();
        let Some(refs) = self.refs.as_mut() else {
            return;
        };
        let sort = [RefSort::Updated, RefSort::Name, RefSort::Recent]
            .into_iter()
            .find(|sort| sort.label() == memo.sort);
        // Nothing remembered yet: the screen keeps what it opened with.
        if sort.is_none() && memo.filter.is_empty() && memo == RefsMemo::default() {
            return;
        }
        if let Some(sort) = sort {
            refs.sort = sort;
        }
        refs.filter = memo.filter.clone();
        refs.side.commit_filter = memo.commit_filter.clone();
        refs.rebuild_rows();
        refs.select_named(self.refs_memo.selected_of(refs.group).as_deref());
    }

    /// Everything a session holds, as it is right now.
    pub fn capture_session(&mut self) -> Session {
        self.remember_refs();
        // The message being typed, wherever it is now: the open editor,
        // staging, or the draft kept from an earlier visit.
        let draft = match (&self.commit_msg_editor, self.mode()) {
            (Some(editor), Mode::EditCommitMessage) => editor.text(),
            _ => (self.staging.as_ref())
                .map(|staging| staging.commit_msg.clone())
                .unwrap_or_else(|| self.commit_draft_memo.clone()),
        };
        Session {
            version: VERSION,
            // Set when it is written.
            stamp: String::new(),
            saved_at: 0,
            view: self.base_view(),
            selected_commit: self.selected_commit().map(|commit| commit.hash.clone()),
            list_offset: self.list_state.offset(),
            commit_order: self.commit_sort.label().to_string(),
            collapsed_merges: {
                let mut merges: Vec<String> = self.collapsed_merges.iter().cloned().collect();
                merges.sort();
                merges
            },
            merge_views: (self.drill_stack.iter())
                .map(|frame| frame.merge_hash.clone())
                .collect(),
            outer_searches: (self.drill_stack.iter())
                .map(|frame| {
                    let outer = &frame.outer_search;
                    SearchMemo::of(
                        &outer.values,
                        outer.file_action,
                        outer.file_full_history,
                        (&outer.matches, outer.filter_active, outer.match_pos),
                    )
                })
                .collect(),
            search: SearchMemo::of(
                &self.search.values,
                self.search.file_action,
                self.search.file_full_history,
                (&self.search.matches, self.search.filter_active, self.search.match_pos),
            ),
            refs: self.refs_memo.clone(),
            stash: (self.stash.as_ref())
                .and_then(|stash| stash.selected())
                .map(|entry| entry.hash.clone()),
            undo: (self.undo_view.as_ref())
                .and_then(|view| view.selected())
                .map(|row| row.entry.id.clone()),
            commit_draft: draft,
            // A pick that still waits for its patch was not seen on
            // screen yet: it is the user's all the same, and kept.
            commit_file: (self.picked_commit_file()).or_else(|| self.picks_pending.commit.clone()),
            view_file: (self.picked_view_file()).or_else(|| self.picks_pending.view.clone()),
        }
    }

    /// Write the session, whatever is on disk (tests; the program's exit
    /// goes through `save_session_guarded`).
    #[cfg(test)]
    pub fn save_session(&mut self) {
        let session = self.stamped_session();
        session.save(&self.repo_path.clone());
    }

    /// On start: read the session and put back what does not need the
    /// history; the rest waits in `session_pending`.
    #[cfg(test)]
    pub fn restore_session(&mut self) {
        let Some(session) = Session::load(&self.repo_path) else {
            return;
        };
        self.restore_session_early(session);
    }

    // ── Several ghh on one repository ────────────────────────────────────

    /// On start of an interactive run that keeps a session: this ghh gets
    /// its id and notes the stamp of the session on disk — its base. A
    /// session on disk with another stamp at exit was saved by another
    /// ghh in between. `restore`: also put that session back (`previous`:
    /// the one a conflict replaced instead).
    pub fn begin_session(&mut self, restore: bool, previous: bool) {
        use std::hash::{BuildHasher, Hasher};
        // Random per process: pid and time alone repeat across machines
        // and reboots; the hasher's keys do not.
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u32(std::process::id());
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        hasher.write_u128(nanos);
        self.session_guard = Some(SessionGuard {
            instance: format!("{}-{:016x}", std::process::id(), hasher.finish()),
            base: Session::load(&self.repo_path).map(|session| session.stamp),
            saves: 0,
            answer: None,
        });
        if !restore {
            return;
        }
        let session = match previous {
            true => Session::load_previous(&self.repo_path),
            false => Session::load(&self.repo_path),
        };
        match session {
            Some(session) => self.restore_session_early(session),
            None if previous => {
                self.status_message = Some("No previous session is kept for this repository.".into());
            }
            None => {}
        }
    }

    /// The session on disk when another ghh saved it since this one
    /// started; `None` when nobody did, or nothing readable is there.
    pub(crate) fn session_conflict(&self) -> Option<Session> {
        let guard = self.session_guard.as_ref()?;
        let on_disk = Session::load(&self.repo_path)?;
        (Some(&on_disk.stamp) != guard.base.as_ref()).then_some(on_disk)
    }

    /// `session_conflict` setting: what to do about another's session.
    fn session_policy(&self) -> &str {
        match self.settings.resolved.session_conflict.as_deref() {
            Some("keep") => "keep",
            Some("overwrite") => "overwrite",
            _ => "ask",
        }
    }

    /// A quitting key was pressed, or another repository is to be opened
    /// (`switch_to`: its root): when another ghh saved a session in
    /// between and the user was not asked yet, ask. Returns whether the
    /// question is on screen (the quit or the switch waits for its
    /// answer).
    pub(crate) fn ask_about_session_conflict(&mut self, switch_to: Option<PathBuf>) -> bool {
        // Asked once per run, and only when the setting is "ask" (the default).
        let unanswered = (self.session_guard.as_ref()).is_some_and(|guard| guard.answer.is_none());
        if !unanswered || self.session_policy() != "ask" {
            return false;
        }
        let Some(other) = self.session_conflict() else {
            return false;
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        // What the other session was looking at, to tell the two apart.
        let view = (other.view.checked_sub(1))
            .and_then(|index| crate::app::features::views::VIEWS.get(index))
            .copied()
            .unwrap_or("List");
        // What leaves this repository: the words of the answers.
        let (verb, stay) = match switch_to {
            Some(_) => ("Switch", "(stay in this repository)"),
            None => ("Quit", "(stay in ghh)"),
        };
        self.switch_pending = switch_to;
        self.open_choice(RefChoice {
            title: verb.into(),
            lines: vec![
                "Another ghh saved its session for this repository".into(),
                format!(
                    "{} (view: {view}{}).",
                    crate::app::features::undo::age_text(now.saturating_sub(other.saved_at)),
                    if other.search.executed { ", with a search" } else { "" }
                ),
                "Saving this one replaces it.".into(),
            ],
            input: None,
            cursor: 0,
            error: None,
            warn_first: false,
            options: vec![
                option(format!("{verb}, keep the other session"), ChoiceAction::QuitKeepSession),
                option(
                    format!("{verb}, save this session   (the other is kept as previous)"),
                    ChoiceAction::QuitSaveSession,
                ),
                option(format!("Cancel                    {stay}"), ChoiceAction::Cancel),
            ],
            selected: 0,
        });
        true
    }

    /// The question was answered with one of the two "Quit" (or
    /// "Switch") answers: ghh ends, or the repository the question was
    /// asked for is opened.
    pub(crate) fn quit_with_session_answer(&mut self, save_this: bool) {
        if let Some(guard) = self.session_guard.as_mut() {
            guard.answer = Some(save_this);
        }
        match self.switch_pending.take() {
            Some(root) => self.switch_to(root),
            None => self.quit_now = true,
        }
    }

    /// The session as it is written: captured now, with this ghh's stamp
    /// (its save counter goes up) and the time.
    fn stamped_session(&mut self) -> Session {
        let mut session = self.capture_session();
        let (instance, save) = match self.session_guard.as_mut() {
            Some(guard) => {
                guard.saves += 1;
                (guard.instance.clone(), guard.saves)
            }
            None => (format!("{}", std::process::id()), 0),
        };
        session.stamp = format!("{instance}:{save}");
        session.saved_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        session
    }

    /// On exit. The session on disk is replaced only when it is the one
    /// this ghh started from (nobody saved in between), when the user
    /// said so, or when the setting says so. Checked and written under a
    /// lock, so two ghh that exit together are handled one after the other.
    pub fn save_session_guarded(&mut self) -> SessionSave {
        let repo = self.repo_path.clone();
        let Some(lock) = SessionLock::take(&repo) else {
            tracing::warn!("session not saved: its lock is held by another ghh");
            return SessionSave::LockBusy;
        };
        let other = self.session_conflict();
        let answer = self.session_guard.as_ref().and_then(|guard| guard.answer);
        // Nobody saved in between: write. Otherwise the user's answer
        // decides, then the setting; unasked "ask" keeps the other.
        let outcome = match (&other, answer, self.session_policy()) {
            (None, _, _) => SessionSave::Written,
            (Some(_), Some(true), _) | (Some(_), None, "overwrite") => SessionSave::Replaced,
            (Some(_), _, _) => SessionSave::KeptOther,
        };
        match outcome {
            SessionSave::KeptOther => {
                tracing::info!("session not saved: another ghh saved one in between, it is kept");
            }
            _ => {
                if outcome == SessionSave::Replaced
                    && let (Some(file), Some(previous)) = (
                        Session::file(&repo),
                        Session::named(&repo, "session.prev.json"),
                    )
                {
                    // What is replaced stays one start away.
                    let _ = std::fs::rename(file, previous);
                }
                let session = self.stamped_session();
                session.save(&repo);
                // This ghh is the one that saved last now.
                if let Some(guard) = self.session_guard.as_mut() {
                    guard.base = Some(session.stamp);
                }
            }
        }
        drop(lock);
        outcome
    }

    /// The first step of restoring, before the history is loaded: search
    /// inputs, what the branches lists remember, the message draft, and
    /// the view that was open (staging too: only a commit waits for the
    /// history) with its selected stash or undo entry. The session then
    /// waits in `session_pending` for the second step, its picked files
    /// in `picks_pending` for their patches.
    pub(crate) fn restore_session_early(&mut self, session: Session) {
        self.apply_search_inputs(&session.search);
        self.refs_memo = session.refs.clone();
        self.commit_draft_memo = session.commit_draft.clone();
        // Every view opens now, staging included: none needs the history.
        if matches!(session.view, 2..=9) {
            self.switch_view_to(session.view);
            if let (Some(stash), Some(hash)) = (self.stash.as_mut(), &session.stash)
                && let Some(row) = stash.entries.iter().position(|entry| &entry.hash == hash)
            {
                let repo = self.repo_path.clone();
                stash.select(&repo, row);
            }
            if let (Some(view), Some(id)) = (self.undo_view.as_mut(), &session.undo)
                && let Some(row) = view.rows.iter().position(|row| &row.entry.id == id)
            {
                view.list_state.select(Some(row));
            }
        }
        self.picks_pending = PendingPicks {
            commit: session.commit_file.clone(),
            view: session.view_file.clone(),
            view_placed: false,
        };
        self.session_pending = Some(session);
    }

    /// Once per main-loop turn while a session waits. During the load: the
    /// saved commit as soon as the list has it. When the history is
    /// there: the second step, unless the user has moved meanwhile.
    pub(crate) fn maybe_restore_session_late(&mut self) {
        if self.session_pending.is_none() {
            return;
        }
        self.note_session_cursor_moved();
        if self.history_loading {
            self.restore_session_cursor_early();
            return;
        }
        // Another order of the list is another load of it: asked for
        // here, and this runs again when that load is in.
        let wants_other_order = (self.session_pending.as_ref())
            .is_some_and(|s| !s.commit_order.is_empty() && s.commit_order != self.commit_sort.label());
        if wants_other_order {
            if let Some(session) = self.session_pending.as_mut() {
                session.commit_order.clear();
            }
            self.toggle_commit_sort();
            return;
        }
        let Some(session) = self.session_pending.take() else {
            return;
        };
        let started = std::time::Instant::now();
        // The load that ended this turn said how long it took; the steps
        // below replace the status, so it is kept and said again after them.
        // After a reload (`reload_history`) the status is the result of
        // what caused it (a pull, a switch): kept whatever it says.
        let from_reload = std::mem::take(&mut self.session_from_reload);
        let mut loaded = (self.status_message.take()).filter(|said| {
            from_reload || said.starts_with(crate::app::features::history_load::LOADED_PREFIX)
        });
        self.session_cursor_home = None;
        if std::mem::take(&mut self.session_cursor_moved) {
            // Everything below moves the cursor or changes the rows under
            // it. The user is somewhere else in the list by now: it stays
            // theirs. What the first step put back is not touched.
            let mut said: Vec<String> = Vec::new();
            match from_reload {
                true => {
                    said.extend(loaded);
                    if session.has_views() {
                        said.push("Views and searches not put back: you moved in the list.".into());
                    }
                }
                false => {
                    said.push("Session restore cancelled: you moved in the list.".into());
                    said.extend(loaded);
                }
            }
            if !said.is_empty() {
                self.status_message = Some(said.join(" "));
            }
            tracing::info!("session: the list is left where the user moved to");
            return;
        }
        // A reload keeps the searches of this run; a start runs the saved
        // ones again only when asked to (`restore_search`).
        let searches = from_reload || self.settings.resolved.restore_search == Some(true);
        let lost = self.restore_views(&session, searches);
        self.schedule_selected_stats_load();
        // The cursor may be far from the top now: the rows around it.
        self.preload_details();
        // A start says the load time last: on a narrow terminal it is
        // that which is cut off, not what the user has to know about the
        // session. A reload says its own result first, as without views.
        let mut said: Vec<String> = Vec::new();
        match from_reload {
            true => said.extend(loaded.take()),
            false => said.push("Session restored.".into()),
        }
        said.extend((!lost.is_empty()).then(|| lost.trim_start().to_string()));
        said.extend(loaded);
        if !said.is_empty() {
            self.status_message = Some(said.join(" "));
        }
        // A line of the debug log (`F12`), like "history loaded".
        let took = started.elapsed();
        tracing::info!("views restored in {:.2}s", took.as_secs_f64());
        self.push_perf_metric("startup.session.restore_late", took);
    }

    /// Put the commit list back as `session` has it, in the list loaded
    /// now: collapsed merges, the merge views with the search of each,
    /// the selected commit and the scroll. Used by a start, a reload and
    /// a rewrite. Returns what the user has to know, to end a status
    /// line with: empty, or sentences with a space before them.
    pub(crate) fn restore_views(&mut self, session: &Session, searches: bool) -> String {
        // What the session names and the repository no longer has.
        let mut missing: Vec<&str> = Vec::new();
        // Views and collapses of the list that was there before go first.
        if !self.drill_stack.is_empty() || !self.collapsed_merges.is_empty() {
            self.drill_stack.clear();
            self.collapsed_merges.clear();
            self.rebuild_visible();
        }

        // Collapsed merges: those still in the list.
        let known: Vec<String> = (session.collapsed_merges.iter())
            .filter(|hash| self.commit_position(hash).is_some())
            .cloned()
            .collect();
        if !known.is_empty() {
            self.collapsed_merges.extend(known);
            self.rebuild_visible();
        }
        // Merge views, outermost first, each entered from a list with its
        // own search (`restore_view_search`). One that cannot be entered
        // ends it: the ones inside it are not reachable either.
        let mut search_waits = false;
        for (level, merge) in session.merge_views.iter().enumerate() {
            let depth = self.drill_stack.len();
            if let Some(outer) = session.outer_searches.get(level) {
                search_waits |= self.restore_view_search(outer, searches);
            }
            if let Some(idx) = self.commit_position(merge) {
                self.select_commit_idx(idx);
                // The merge is no match of the filter of this list (the
                // view was entered with `\` from a commit inside it): in
                // with the filter off, and the frame gets it back.
                let hidden =
                    self.search.filter_active && self.selected_commit_index() != Some(idx);
                if hidden {
                    self.toggle_search_filter();
                    self.select_commit_idx(idx);
                }
                if self.selected_commit_index() == Some(idx) {
                    self.drill_into_selected();
                }
                match (hidden, self.drill_stack.len() > depth) {
                    (true, true) => {
                        if let Some(frame) = self.drill_stack.last_mut() {
                            frame.outer_search.filter_active = true;
                        }
                    }
                    (true, false) => self.toggle_search_filter(),
                    (false, _) => {}
                }
            }
            if self.drill_stack.len() == depth {
                missing.push("the merge view");
                break;
            }
        }
        // The search of the view the user was in.
        search_waits |= self.restore_view_search(&session.search, searches);

        if let Some(hash) = &session.selected_commit {
            match self.commit_position(hash) {
                Some(idx) => {
                    self.select_commit_idx(idx);
                    if self.selected_commit_index() == Some(idx) {
                        // The list scrolled as it was, only when the commit could be
                        // selected (it may be hidden by a filter or a collapsed merge).
                        let rows = self.visible.len().saturating_sub(1);
                        *self.list_state.offset_mut() = session.list_offset.min(rows);
                    }
                }
                None => missing.push("the selected commit"),
            }
        }
        let mut said = String::new();
        if search_waits {
            said.push_str(" Last search is in the search fields: / Enter runs it.");
        }
        if !missing.is_empty() {
            said.push_str(&format!(" No longer there: {}.", missing.join(", ")));
        }
        said
    }

    /// The list is about to be loaded again: what it shows now waits as
    /// a session in memory and is put back when the load is in, by the
    /// second step of a start. A session of the start that still waits
    /// stays: the list has nothing of its own yet.
    pub(crate) fn keep_views_over_reload(&mut self) {
        if self.session_pending.is_some() {
            return;
        }
        let views = self.capture_session();
        // The reload puts the cursor back on this commit: the user being
        // there is not the user having moved.
        self.session_cursor_home = views.selected_commit.clone();
        self.session_cursor_moved = false;
        self.session_from_reload = true;
        self.session_pending = Some(views);
    }

    /// While a session waits: has the user taken the commit list over?
    /// The cursor starts on the newest commit, or on the commit
    /// `restore_session_cursor_early` put it on, and during a load
    /// nothing but the user moves it from there, enters a merge or
    /// searches. Kept once seen: back on that commit, the list is still
    /// theirs.
    fn note_session_cursor_moved(&mut self) {
        // A reload is putting the cursor back on its commit: not the user.
        if self.pending_reselect_hash.is_some() {
            return;
        }
        let home = (self.session_cursor_home.as_ref()).or(self.commits.first().map(|c| &c.hash));
        let selected = self.selected_commit().map(|commit| &commit.hash);
        // A reload started on the working tree row finds the cursor there.
        let was_on_tree = self.session_from_reload
            && (self.session_pending.as_ref()).is_some_and(|s| s.selected_commit.is_none());
        if (self.working_tree_selected() && !was_on_tree)
            || (selected.is_some() && selected != home)
            || !self.drill_stack.is_empty()
            || !self.search.matches.is_empty()
        {
            self.session_cursor_moved = true;
        }
    }

    /// During the load: the saved commit is selected as soon as a batch
    /// has it, not when the whole history is in. Only for a session whose
    /// rows are the plain list in the order being loaded: a merge view, a
    /// collapsed merge or a filter gives other rows, and those need the
    /// whole history. The second step does the same again, and the rest.
    fn restore_session_cursor_early(&mut self) {
        if self.session_cursor_moved || self.session_cursor_home.is_some() {
            return;
        }
        let Some(session) = self.session_pending.as_ref() else {
            return;
        };
        let plain = session.merge_views.is_empty()
            && session.collapsed_merges.is_empty()
            && !session.search.filter
            && (session.commit_order.is_empty() || session.commit_order == self.commit_sort.label());
        let (Some(hash), true) = (session.selected_commit.clone(), plain) else {
            return;
        };
        let offset = session.list_offset;
        let Some(idx) = self.commit_position(&hash) else {
            return;
        };
        self.select_commit_idx(idx);
        if self.selected_commit_index() != Some(idx) {
            return;
        }
        let rows = self.visible.len().saturating_sub(1);
        *self.list_state.offset_mut() = offset.min(rows);
        self.session_cursor_home = Some(hash);
        self.schedule_selected_stats_load();
        self.preload_details();
    }

    // ── Files picked in a Files column ───────────────────────────────────

    /// The file picked in the commit list's Files column, as a session
    /// keeps it.
    fn picked_commit_file(&self) -> Option<PickedFile> {
        let path = self.picked_diff_path()?.to_string();
        let of = self.selected_diff_key()?.to_string();
        Some(PickedFile { of, path })
    }

    /// The same of the view that is open: Stashes, the Undo list or
    /// Branches / Tags.
    fn picked_view_file(&self) -> Option<PickedFile> {
        let (of, files) = if let Some(stash) = self.stash.as_ref() {
            (stash.selected()?.hash.clone(), &stash.files)
        } else if let Some(view) = self.undo_view.as_ref() {
            (view.changes_for.clone()?, &view.files)
        } else {
            let side = &self.refs.as_ref()?.side;
            (side.changes_for.clone()?, &side.files)
        };
        let path = files.picked_path()?.to_string();
        Some(PickedFile { of, path })
    }

    /// Once per main-loop turn: a pick of the session is made when the
    /// patch it belongs to has been read. A patch that no longer has the
    /// file shows all its files. A pick whose row is not the selected
    /// one any more (the user moved, or it is gone) is dropped.
    pub(crate) fn restore_picked_files(&mut self) {
        if self.picks_pending.commit.is_some() {
            self.restore_commit_pick();
        }
        if self.picks_pending.view.is_some() {
            self.restore_view_pick();
        }
    }

    fn restore_commit_pick(&mut self) {
        // The cursor is not on its commit before the second step is done.
        if self.session_pending.is_some() || self.history_loading {
            return;
        }
        let Some(pick) = self.picks_pending.commit.take() else {
            return;
        };
        if self.selected_diff_key() != Some(pick.of.as_str()) {
            return;
        }
        // Read when the diff pane is shown; until then the pick waits.
        if !self.commit_diff_file_cache.contains_key(&pick.of) {
            self.picks_pending.commit = Some(pick);
            return;
        }
        self.select_files_path(&pick.path);
    }

    fn restore_view_pick(&mut self) {
        let Some(pick) = self.picks_pending.view.take() else {
            return;
        };
        let mut placed = std::mem::take(&mut self.picks_pending.view_placed);
        let mut waits = false;
        if let Some(stash) = self.stash.as_mut() {
            // The patch of a stash is read when the stash is selected.
            if stash.selected().is_some_and(|entry| entry.hash == pick.of) {
                stash.files.pick_path(&pick.path, &mut stash.diff_scroll);
            }
        } else if let Some(view) = self.undo_view.as_mut() {
            if view.selected().is_some_and(|row| row.entry.id == pick.of) {
                match view.changes_shown() {
                    true => view.files.pick_path(&pick.path, &mut view.changes_scroll),
                    false => waits = true,
                }
            }
        } else if let Some(refs) = self.refs.as_mut() {
            let named = refs.selected().map(|entry| &entry.full_name);
            let row = (refs.preview.iter()).position(|commit| commit.short_hash == pick.of);
            if named.is_none() || named != refs.preview_for.as_ref() {
                // The commits of the selected ref are still being read.
                waits = named.is_some();
            } else if let Some(row) = row {
                // The commits pane opens on the newest commit: the cursor
                // goes to the commit of the pick, once.
                if !placed {
                    refs.select_commit_by(row as isize - refs.side.selected as isize);
                    placed = true;
                }
                if refs.side.selected == row {
                    match refs.changes_shown() {
                        true => {
                            let side = &mut refs.side;
                            side.files.pick_path(&pick.path, &mut side.changes_scroll);
                        }
                        false => waits = true,
                    }
                }
            }
        }
        if waits {
            self.picks_pending.view = Some(pick);
            self.picks_pending.view_placed = placed;
        }
    }

    /// The inputs of a search as a session kept them.
    fn apply_search_inputs(&mut self, memo: &SearchMemo) {
        let mut values = memo.values.clone();
        // Written by a ghh without the code field.
        if values.len() + 1 == SearchField::ALL.len() {
            values.insert(SearchField::Code.index(), String::new());
        }
        for (value, saved) in self.search.values.iter_mut().zip(&values) {
            value.clone_from(saved);
        }
        if let Some(action) = FileAction::ALL.get(memo.file_action) {
            self.search.file_action = *action;
        }
        self.search.file_full_history = memo.full_history;
    }

    /// Put the search of the view shown now back: its inputs, and, when
    /// it had matches and `run` is set, the search run again with its
    /// filter and `n`/`N` position. What the view took over from the list outside on
    /// entering is not its search and goes first. A search for a file
    /// over the whole list of a large repository, or for code, makes git
    /// read the history (seconds and more): it is started beside the UI and
    /// its result comes later (`maybe_finish_file_search`). Returns true
    /// when such a search could not be started: its inputs are back,
    /// running it is the user's call.
    fn restore_view_search(&mut self, memo: &SearchMemo, run: bool) -> bool {
        self.apply_search_inputs(memo);
        self.search.clear_matches();
        if std::mem::take(&mut self.search.filter_active) {
            self.rebuild_visible();
        }
        // Not `run`: the inputs are all that comes back.
        if !memo.executed || !run {
            return false;
        }
        let typed = |field| !self.search.value(field).trim().is_empty();
        // A text in no file is looked for beside the UI in any case.
        let beside = match typed(SearchField::File) {
            true => self.commits.len() >= self.file_search_background_from,
            false => typed(SearchField::Code),
        };
        if beside && self.drill_stack.is_empty() {
            // git works on it beside the UI; the result comes with its
            // filter and position when it is there.
            self.execute_search_as(Some((memo.filter, memo.match_pos)));
            self.search.notice = None;
            return self.file_search_job.is_none();
        }
        self.open_search();
        self.execute_search();
        if matches!(self.mode(), Mode::Search) {
            self.cancel_search(); // no match any more
            return false;
        }
        if memo.filter && !self.search.filter_active {
            self.toggle_search_filter();
        }
        let last = self.search.matches.len().saturating_sub(1);
        self.search.match_pos = memo.match_pos.min(last);
        false
    }

    /// The row a session restored, for its tests.
    #[cfg(test)]
    pub(crate) fn selected_hash(&self) -> Option<String> {
        match self.list_state.selected().and_then(|row| self.visible.get(row)) {
            Some(crate::app::models::VisibleRow::Commit { idx, .. }) => {
                Some(self.commits[*idx].hash.clone())
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::models::ConfirmAction;
    use crate::git;
    use crate::git::refs::testing::{repo, run};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    /// A repository with a merge in its history, two stashes, and an app
    /// on it with the history in.
    fn fixture(name: &str) -> (App, std::path::PathBuf) {
        let dir = repo(name);
        run(&dir, &["merge", "-q", "--no-ff", "topic", "-m", "merge topic"]);
        for n in 1..=2 {
            std::fs::write(dir.join("a.txt"), format!("stash {n}\n")).unwrap();
            run(&dir, &["stash", "-q"]);
        }
        (started(&dir), dir)
    }

    /// A start of ghh: the app, its history loaded.
    fn started(dir: &Path) -> App {
        let mut app = App::new(dir.to_path_buf(), false);
        // The tests here are about the whole restore, saved searches run
        // again: the setting that is off by default.
        app.settings.resolved.restore_search = Some(true);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        let commits = git::load_commits(dir, app.commit_sort).unwrap();
        app.replace_commits(commits);
        app.head_hash = git::head_commit_hash(dir);
        app
    }

    /// Turn the loop until the file search git works on is taken in.
    fn finish_file_search(app: &mut App) {
        for _ in 0..2000 {
            app.maybe_finish_file_search();
            if app.file_search_job.as_ref().is_none_or(|job| job.is_done()) {
                return app.maybe_finish_file_search();
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the file search did not end");
    }

    /// A file search over the whole list of a large repository runs
    /// beside the UI: the popup closes, the result comes on a later turn
    /// and is the one the search gives at once.
    #[test]
    fn file_search_runs_beside_the_ui() {
        let (mut app, dir) = fixture("file-search-beside");
        let file = SearchField::File.index();
        app.open_search();
        app.search.values[file] = "a.txt".into();
        app.execute_search();
        let at_once = app.search.matches.clone();
        assert!(!at_once.is_empty() && app.file_search_job.is_none());

        // The search before, its filter and the place in the list go
        // when the new search starts.
        app.toggle_search_filter();
        app.select_commit_idx(*at_once.last().unwrap());
        app.file_search_background_from = 0;
        app.open_search();
        app.execute_search();
        assert!(matches!(app.mode(), Mode::Normal), "the popup is left");
        assert!(app.search.matches.is_empty() && app.file_search_job.is_some());
        assert!(!app.search.filter_active);
        assert_eq!(app.list_state.selected(), Some(0));
        finish_file_search(&mut app);
        assert_eq!(app.search.matches, at_once);
        assert_eq!(app.selected_commit_index(), at_once.first().copied());
        assert!(app.status_message.as_deref().unwrap().starts_with("Search: "));

        // Under a popup the result waits: nothing moves under a question.
        app.clear_search_results();
        app.open_search();
        app.execute_search();
        app.open_search();
        finish_file_search(&mut app);
        assert!(app.search.matches.is_empty());
        assert!(app.file_search_job.as_ref().is_some_and(|job| job.is_done()));
        app.cancel_search();
        app.maybe_finish_file_search();
        assert_eq!(app.search.matches, at_once);

        // Esc in the list stops git.
        app.open_search();
        app.execute_search();
        app.process_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.file_search_job.is_none());
        assert_eq!(app.status_message.as_deref(), Some("File search stopped."));
        assert!(app.search.matches.is_empty());

        // No match: said in the status line, there is no popup to say it in.
        app.open_search();
        app.search.values[file] = "no-such-file".into();
        app.execute_search();
        finish_file_search(&mut app);
        assert!(app.search.matches.is_empty());
        assert!(app.status_message.as_deref().unwrap().starts_with("No matches"));

        // A merge view entered meanwhile: the result is the one of the
        // list outside, and is there on the way back.
        app.open_search();
        app.search.values[file] = "a.txt".into();
        app.execute_search();
        select(&mut app, "merge topic");
        app.drill_into_selected();
        assert_eq!(app.drill_stack.len(), 1);
        finish_file_search(&mut app);
        assert_eq!(app.drill_stack[0].outer_search.matches, at_once);
        app.drill_back();
        assert_eq!(app.search.matches, at_once);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A repository with `needle` added by Ann, then by Bob in another
    /// file, then removed by Ann, and two commits without it. With the
    /// app the hashes of the three, newest first.
    fn code_fixture(name: &str) -> (App, PathBuf, [String; 3]) {
        let dir = repo(name);
        let mut hashes = Vec::new();
        let mut write = |file: &str, text: &str, author: &str| {
            std::fs::write(dir.join(file), text).unwrap();
            run(&dir, &["add", "-A"]);
            run(&dir, &["commit", "-q", "-m", file, "--author", &format!("{author} <x@example.com>")]);
            hashes.insert(0, crate::git::head_commit_hash(&dir).unwrap());
        };
        write("one.rs", "let needle = 1;\n", "Ann");
        write("two.rs", "// needle\nfn two() {}\n", "Bob");
        write("three.rs", "nothing\n", "Bob");
        write("one.rs", "let thread = 1;\n", "Ann");
        write("three.rs", "nothing new\n", "Ann");
        let found = [hashes[1].clone(), hashes[3].clone(), hashes[4].clone()];
        (started(&dir), dir, found)
    }

    fn matched(app: &App) -> Vec<String> {
        app.search.matches.iter().map(|&idx| app.commits[idx].hash.clone()).collect()
    }

    fn search_for(app: &mut App, fields: &[(SearchField, &str)]) {
        app.open_search();
        app.search.values = Default::default();
        for (field, text) in fields {
            app.search.values[field.index()] = text.to_string();
        }
        app.execute_search();
    }

    /// The code field finds the commits that add or remove the text; the
    /// other fields narrow it, a file too; nothing found is said in the
    /// popup. The same beside the UI, with the words of a code search.
    #[test]
    fn a_code_search_finds_what_commits_add_and_remove() {
        use SearchField::{Author, Code, File};
        let (mut app, dir, [removed, bob, added]) = code_fixture("code-search-app");
        search_for(&mut app, &[(Code, " needle ")]);
        assert_eq!(matched(&app), [removed.clone(), bob.clone(), added.clone()]);
        assert_eq!(app.selected_hash(), Some(removed.clone()), "on the newest one");
        assert!(app.status_message.as_deref().unwrap().contains("(code "), "{:?}", app.status_message);
        search_for(&mut app, &[(Code, "needle"), (Author, "bob")]);
        assert_eq!(matched(&app), std::slice::from_ref(&bob));
        search_for(&mut app, &[(Code, "needle"), (File, "one.rs")]);
        assert_eq!(matched(&app), [removed.clone(), added.clone()]);
        // No alternatives in this field: the words are the text.
        search_for(&mut app, &[(Code, "needle OR thread")]);
        assert!(matched(&app).is_empty());
        assert!(app.search.notice.as_deref().unwrap().starts_with("No matches"));
        app.cancel_search();

        app.file_search_background_from = 0;
        for fields in [&[(Code, "needle")][..], &[(Code, "needle"), (File, "*.rs")]] {
            search_for(&mut app, fields);
            assert!(app.file_search_job.is_some() && matches!(app.mode(), Mode::Normal));
            finish_file_search(&mut app);
            assert_eq!(matched(&app), [removed.clone(), bob.clone(), added.clone()]);
        }
        search_for(&mut app, &[(Code, "needle")]);
        app.process_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.status_message.as_deref(), Some("Code search stopped."));

        // The bar of the list: to the match nearest to the selection.
        app.select_commit_idx(app.commit_position(&added).unwrap());
        for key in ":code needle".chars() {
            press(&mut app, key);
        }
        app.process_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        finish_file_search(&mut app);
        assert_eq!(app.selected_hash(), Some(added));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Inside a merge view only its commits are looked at, at once.
    #[test]
    fn a_code_search_in_a_merge_view_stays_in_it() {
        let (mut app, dir) = fixture("code-search-view");
        app.file_search_background_from = 0;
        select(&mut app, "merge topic");
        app.drill_into_selected();
        // "main two" is the text of a commit outside the view.
        search_for(&mut app, &[(SearchField::Code, "main two")]);
        assert!(app.search.notice.as_deref().unwrap().starts_with("No matches in this merge view"));
        app.cancel_search();
        // Added by the first commit of the branch, replaced by the second.
        search_for(&mut app, &[(SearchField::Code, "topic one")]);
        assert!(app.file_search_job.is_none());
        assert_eq!(matched(&app).len(), 2);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The diffs are searched for the text of a code search. Another text
    /// typed there stays when the search goes; a dropped one stays dropped.
    #[test]
    fn the_diff_looks_for_the_text_of_a_code_search() {
        use SearchField::{Code, Message};
        let (mut app, dir, _) = code_fixture("code-search-diff");
        let find = |app: &mut App| {
            app.refresh_diff_look();
            app.diff_look.find.text.clone()
        };
        search_for(&mut app, &[(Code, "needle")]);
        assert_eq!(find(&mut app), "needle");
        app.drop_diff_find();
        assert_eq!(find(&mut app), "", "dropped by the user");
        search_for(&mut app, &[(Code, "thread")]);
        assert_eq!(find(&mut app), "thread");
        app.clear_search_results();
        assert_eq!(find(&mut app), "");
        search_for(&mut app, &[(Code, "thread")]);
        assert_eq!(find(&mut app), "thread");
        app.diff_look.find.text = "typed".into();
        search_for(&mut app, &[(Message, "one.rs")]);
        assert_eq!(find(&mut app), "typed");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A kept code search comes back with its filter and position, run
    /// beside the UI. Inputs kept before there was a code field go to
    /// the fields they were typed in.
    #[test]
    fn a_kept_code_search_is_run_again() {
        let (mut app, dir, hashes) = code_fixture("code-search-kept");
        let mut memo = SearchMemo {
            values: vec![String::new(); SearchField::ALL.len()],
            executed: true,
            filter: true,
            match_pos: 2,
            full_history: true,
            ..Default::default()
        };
        memo.values[SearchField::Code.index()] = "needle".into();
        assert!(!app.restore_view_search(&memo, true));
        assert!(app.file_search_job.is_some(), "beside the UI, however few the commits are");
        finish_file_search(&mut app);
        assert_eq!(matched(&app), hashes);
        assert!(app.search.filter_active && app.search.match_pos == 2);

        let mut old: Vec<String> = vec![String::new(); SearchField::ALL.len() - 1];
        (old[6], old[7], old[8]) = ("a.rs".into(), "main".into(), "v1".into());
        app.apply_search_inputs(&SearchMemo { values: old, ..Default::default() });
        let value = |field| app.search.value(field);
        assert_eq!((value(SearchField::File), value(SearchField::Code)), ("a.rs", ""));
        assert_eq!((value(SearchField::Branch), value(SearchField::Tag)), ("main", "v1"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// git prints the hashes of a file search while it walks: the list
    /// goes to the first match as soon as one is there, later matches
    /// are added where they belong and leave the cursor and the `n`/`N`
    /// place alone. Until git is done `z` waits and `n`/`N` do not wrap.
    /// `Esc` keeps what was found, said to be a part.
    #[test]
    fn a_file_search_shows_its_matches_as_git_finds_them() {
        let dir = repo("file-search-as-found");
        for n in 1..=3 {
            std::fs::write(dir.join("found.txt"), format!("{n}\n")).unwrap();
            run(&dir, &["add", "found.txt"]);
            run(&dir, &["commit", "-q", "-m", &format!("found {n}")]);
        }
        let mut app = started(&dir);
        app.open_search();
        app.search.values[SearchField::File.index()] = "found.txt".into();
        app.execute_search();
        let all = app.search.matches.clone();
        assert!(all.len() >= 3, "{all:?}");
        let hash = |app: &App, idx: usize| app.commits[idx].hash.clone();
        let (older, newer) = all.split_at(1);
        let older: Vec<String> = older.iter().map(|&idx| hash(&app, idx)).collect();
        let newer: Vec<String> = newer.iter().map(|&idx| hash(&app, idx)).collect();

        app.clear_search_results();
        app.file_search_background_from = 0;
        app.open_search();
        app.execute_search();
        app.file_search_job.as_mut().unwrap().hold(&dir);
        app.maybe_finish_file_search();
        assert!(app.search.matches.is_empty() && app.file_search_runs());

        // The matches lower in the list come first here.
        app.file_search_job.as_mut().unwrap().found(&newer);
        app.maybe_finish_file_search();
        assert_eq!(app.search.matches, all[1..]);
        assert_eq!(app.selected_commit_index(), Some(all[1]), "the first match known");
        assert_eq!(app.search.active_file_patterns, ["found.txt"]);
        press(&mut app, 'z');
        assert!(!app.search.filter_active);
        assert!(app.status_message.as_deref().unwrap().starts_with("z: when the search is done"));
        press(&mut app, 'N');
        assert_eq!(app.selected_commit_index(), Some(all[1]), "no wrap to a last match not known");
        press(&mut app, 'n');
        assert_eq!((app.search.match_pos, app.selected_commit_index()), (1, Some(all[2])));

        // One more, above them: the cursor and its match stay.
        app.file_search_job.as_mut().unwrap().found(&older);
        app.maybe_finish_file_search();
        assert_eq!(app.search.matches, all);
        assert_eq!((app.search.match_pos, app.selected_commit_index()), (2, Some(all[2])));
        assert!(app.file_search_runs());

        app.process_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.file_search_job.is_none() && app.search.partial);
        assert_eq!(app.search.matches, all, "what was found stays");
        assert!(app.status_message.as_deref().unwrap().starts_with("File search stopped: "));
        app.clear_search_results();
        assert!(!app.search.partial);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A file search started in the `:` bar (`features::go`): the list
    /// stays on its row while git reads, and the first matches known
    /// stand on the one nearest to that row, not on the first.
    #[test]
    fn a_file_search_of_the_go_bar_stands_on_the_nearest_match() {
        let dir = repo("file-search-go");
        for n in 1..=3 {
            std::fs::write(dir.join("found.txt"), format!("{n}\n")).unwrap();
            run(&dir, &["add", "found.txt"]);
            run(&dir, &["commit", "-q", "-m", &format!("found {n}")]);
        }
        let mut app = started(&dir);
        app.open_search();
        app.search.values[SearchField::File.index()] = "found.txt".into();
        app.execute_search();
        let all = app.search.matches.clone();
        assert!(all.len() >= 3, "{all:?}");
        let hashes: Vec<String> = all.iter().map(|&idx| app.commits[idx].hash.clone()).collect();
        let last = *all.last().unwrap();

        app.clear_search_results();
        app.file_search_background_from = 0;
        app.select_commit_idx(last);
        for letter in ":f found.txt".chars() {
            press(&mut app, letter);
        }
        app.process_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.diff_look.go.is_none() && app.file_search_job.is_some());
        assert_eq!(app.selected_commit_index(), Some(last), "the list stays where it was");
        app.file_search_job.as_mut().unwrap().hold(&dir);
        app.file_search_job.as_mut().unwrap().found(&hashes);
        app.maybe_finish_file_search();
        assert_eq!(app.search.matches, all);
        assert_eq!((app.search.match_pos, app.selected_commit_index()), (all.len() - 1, Some(last)));
        app.file_search_job = None;

        // What the bar went to is kept for `↑`, newest first; a row
        // number and a text that found nothing are not.
        use crate::app::editor::history::{InputHistory, InputKind};
        app.input_history = InputHistory::load(&dir, true, None);
        for text in [":m found 1\n", ":2\n", ":author nobody\n", "\u{1b}", ":found 2\n"] {
            for letter in text.chars() {
                let code = match letter {
                    '\n' => KeyCode::Enter,
                    '\u{1b}' => KeyCode::Esc,
                    letter => KeyCode::Char(letter),
                };
                app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
            }
        }
        assert_eq!(app.input_history.entries(InputKind::Go), ["found 2", "m found 1"]);
        press(&mut app, ':');
        app.process_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(app.diff_look.go.as_ref().unwrap().text, "found 2");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    fn press(app: &mut App, c: char) {
        app.process_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }

    /// Hash of the commit with this message.
    fn hash_of(app: &App, message: &str) -> String {
        (app.commits.iter())
            .find(|c| c.message == message)
            .unwrap_or_else(|| panic!("{message} not in the list"))
            .hash
            .clone()
    }

    /// Select the commit with this message in the list.
    fn select(app: &mut App, message: &str) {
        let hash = hash_of(app, message);
        let idx = app.commit_position(&hash).unwrap();
        app.select_commit_idx(idx);
    }

    /// A start in the branches view, then `Esc`: the commit list's diff
    /// pane has another size than the one of the branches. The diff of
    /// the selected commit, read at the start, is still there — it was
    /// thrown away and never read again ("Loading commit data...").
    #[test]
    fn a_start_in_the_branches_view_keeps_the_diff_of_the_selected_commit() {
        let (mut app, dir) = fixture("session-refs-diff");
        app.show_commit_diff = true;
        select(&mut app, "merge topic");
        press(&mut app, '2');
        app.save_session();

        let mut next = started(&dir);
        next.show_commit_diff = true;
        next.restore_session();
        next.maybe_restore_session_late();
        assert_eq!(next.current_view(), Some(2));
        // The restore asked the background reader for the selected commit
        // and the rows around it.
        next.settle_details();
        let hash = next.selected_hash().unwrap();
        assert!(next.commit_diff_cache.contains_key(&hash));
        assert!(next.commit_diff_cache.len() > 1, "its neighbours too");

        next.process_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(next.current_view(), Some(1));
        next.picture_pane = u32::MAX; // the list's pane: another size
        next.maybe_refit_pictures();
        assert!(next.commit_diff_cache.contains_key(&hash), "text: shown at once");
    }

    /// The history of a large repository takes seconds. A user who moved
    /// in the list meanwhile stays where they are: no jump to the saved
    /// commit, no merge view, no search, no other view. Back on the first
    /// row they have still taken the list over.
    #[test]
    fn a_user_who_moved_during_the_load_keeps_their_place() {
        let (mut app, dir) = fixture("session-moved");
        let merge = hash_of(&app, "merge topic");
        select(&mut app, "merge topic");
        app.drill_into_selected();
        select(&mut app, "topic one");
        app.open_search();
        app.search.values[SearchField::Quick.index()] = "topic".into();
        app.execute_search();
        app.save_session();
        assert_eq!(Session::load(&dir).unwrap().merge_views, [merge]);

        for back_to_top in [false, true] {
            let mut next = started(&dir);
            next.restore_session();
            next.history_loading = true;
            next.maybe_restore_session_late(); // a turn of the loop, still loading
            assert!(!next.session_cursor_moved, "nothing moved yet");
            press(&mut next, 'j'); // onto the newest commit: where a start is
            press(&mut next, 'j');
            next.maybe_restore_session_late();
            if back_to_top {
                press(&mut next, 'k');
                next.maybe_restore_session_late();
            }
            let place = (next.list_state.selected(), next.selected_hash());
            assert_eq!(place.0, Some(if back_to_top { 0 } else { 1 }));

            next.history_loading = false;
            next.status_message = Some("Full history loaded in 0.10s: 3 commits.".into());
            next.maybe_restore_session_late();
            assert!(next.session_pending.is_none() && !next.session_cursor_moved);
            assert_eq!((next.list_state.selected(), next.selected_hash()), place);
            assert!(next.drill_stack.is_empty() && next.search.matches.is_empty());
            assert_eq!(next.current_view(), Some(1));
            // What needs no history is back all the same.
            assert_eq!(next.search.values[SearchField::Quick.index()], "topic");
            assert_eq!(
                next.status_message.as_deref(),
                Some(
                    "Session restore cancelled: you moved in the list. \
                     Full history loaded in 0.10s: 3 commits."
                )
            );
        }

        // Untouched: the list as it was left.
        let mut next = started(&dir);
        next.restore_session();
        next.maybe_restore_session_late();
        assert_eq!(next.drill_stack.len(), 1);
        assert_eq!(next.selected_hash(), Some(hash_of(&app, "topic one")));
    }

    /// The saved commit is selected as soon as the list has it, while the
    /// history still loads. Moving from it afterwards keeps the user's
    /// place; staying on it, the second step finishes the restore. A
    /// session inside a merge view waits for the whole history.
    #[test]
    fn the_saved_commit_is_selected_while_the_history_still_loads() {
        let (mut app, dir) = fixture("session-early");
        select(&mut app, "topic one");
        let saved = hash_of(&app, "topic one");
        app.save_session();

        let loading = |dir: &Path| {
            let mut next = started(dir);
            next.restore_session();
            next.history_loading = true;
            next.maybe_restore_session_late(); // a turn of the loop
            next
        };
        let mut next = loading(&dir);
        assert_eq!(next.selected_hash().as_deref(), Some(saved.as_str()));
        assert!(next.session_pending.is_some() && !next.session_cursor_moved);
        next.maybe_restore_session_late();
        assert!(!next.session_cursor_moved, "on the saved commit: not moved");
        next.history_loading = false;
        next.maybe_restore_session_late();
        assert_eq!(next.selected_hash().as_deref(), Some(saved.as_str()));
        assert_eq!(next.status_message.as_deref(), Some("Session restored."));
        assert_eq!(next.session_cursor_home, None);

        // Moved from the saved commit: the place is the user's.
        let mut next = loading(&dir);
        press(&mut next, 'j');
        let place = next.selected_hash();
        assert_ne!(place.as_deref(), Some(saved.as_str()));
        next.maybe_restore_session_late();
        next.history_loading = false;
        next.maybe_restore_session_late();
        assert_eq!(next.selected_hash(), place);
        assert!(next.status_message.as_deref().unwrap().contains("restore cancelled"));

        // Not in the list yet: nothing is selected for it, and nothing
        // counts as moved.
        let mut next = started(&dir);
        next.restore_session();
        next.history_loading = true;
        let all = std::mem::take(&mut next.commits);
        let at = all.iter().position(|c| c.hash == saved).unwrap();
        next.replace_commits(all[..at].to_vec());
        next.history_loading = true;
        next.maybe_restore_session_late();
        assert_eq!(next.session_cursor_home, None);
        assert!(!next.session_cursor_moved);

        // Inside a merge view: its rows need the whole history.
        select(&mut app, "merge topic");
        app.drill_into_selected();
        select(&mut app, "topic one");
        app.save_session();
        let next = loading(&dir);
        assert_eq!(next.session_cursor_home, None);
        assert!(next.drill_stack.is_empty() && !next.session_cursor_moved);
    }

    /// Every view has its own search, and the session keeps them all:
    /// quit three views deep, each with another search, and every way
    /// back after the next start shows the search of the view arrived in.
    #[test]
    fn the_search_of_every_view_comes_back() {
        use crate::git::refs::testing::commit;
        // main: root - main two - merge topic; topic: one, two, merge sub;
        // sub: sub one.
        let dir = repo("session-searches");
        run(&dir, &["checkout", "-q", "topic"]);
        run(&dir, &["checkout", "-q", "-b", "sub"]);
        commit(&dir, "s.txt", "sub one");
        run(&dir, &["checkout", "-q", "topic"]);
        run(&dir, &["merge", "-q", "--no-ff", "sub", "-m", "merge sub"]);
        run(&dir, &["checkout", "-q", "main"]);
        run(&dir, &["merge", "-q", "--no-ff", "topic", "-m", "merge topic"]);
        let mut app = started(&dir);
        let search = |app: &mut App, text: &str| {
            app.open_search();
            app.search.values[SearchField::Message.index()] = text.into();
            app.execute_search();
            assert!(!app.search.matches.is_empty(), "{text}: {:?}", app.search.notice);
        };
        // (what is typed, the matches, the filter) of the view shown.
        let shown = |app: &App| {
            (
                app.search.values[SearchField::Message.index()].clone(),
                app.search.matches.clone(),
                app.search.filter_active,
            )
        };

        search(&mut app, "topic");
        let view_1 = shown(&app);
        select(&mut app, "merge topic");
        app.drill_into_selected();
        search(&mut app, "sub");
        app.toggle_search_filter();
        app.move_search_match(true);
        let (view_2, pos_2) = (shown(&app), app.search.match_pos);
        select(&mut app, "merge sub");
        app.drill_into_selected();
        assert_eq!(app.drill_stack.len(), 2, "{:?}", app.status_message);
        search(&mut app, "one");
        let view_3 = shown(&app);
        assert!(view_1 != view_2 && view_2 != view_3 && view_2.2);

        let saved = app.capture_session();
        assert_eq!(saved.outer_searches.len(), 2);
        assert_eq!(saved.outer_searches[0].values[SearchField::Message.index()], "topic");
        assert_eq!(saved.outer_searches[1].values[SearchField::Message.index()], "sub");
        assert!(saved.outer_searches[1].filter && saved.outer_searches[1].executed);
        app.save_session();

        let mut next = started(&dir);
        next.restore_session();
        next.maybe_restore_session_late();
        assert_eq!(next.status_message.as_deref(), Some("Session restored."));
        assert_eq!(next.drill_stack.len(), 2);
        assert_eq!(shown(&next), view_3);
        next.drill_back();
        assert_eq!((shown(&next), next.search.match_pos), (view_2, pos_2));
        assert!(next.filter_applies());
        next.drill_back();
        assert_eq!(shown(&next), view_1);

        // A session of a ghh that kept one search only: every view starts
        // with it, as before.
        let mut old = Session::load(&dir).unwrap();
        old.outer_searches.clear();
        old.save(&dir);
        let mut next = started(&dir);
        next.restore_session();
        next.maybe_restore_session_late();
        assert_eq!(next.drill_stack.len(), 2);
        assert_eq!(shown(&next), view_3);
        next.drill_back();
        assert_eq!(shown(&next).0, "one");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Everything the session holds comes back on the next start.
    /// Without the setting `restore_search` a start does not run the
    /// saved search: what was typed is back, nothing is searched, the
    /// list is whole and the selected commit is still put back.
    #[test]
    fn a_start_does_not_run_the_saved_search_unless_asked_to() {
        let (mut app, dir) = fixture("session-no-search");
        app.open_search();
        app.search.values[SearchField::Quick.index()] = "topic".into();
        app.execute_search();
        assert!(app.search.matches.len() >= 3, "{:?}", app.status_message);
        app.toggle_search_filter();
        select(&mut app, "topic one");
        let selected = hash_of(&app, "topic one");
        app.save_session();

        let mut next = started(&dir);
        next.settings.resolved.restore_search = None;
        next.restore_session();
        next.maybe_restore_session_late();
        assert!(next.session_pending.is_none());
        assert_eq!(next.search.values[SearchField::Quick.index()], "topic");
        assert!(next.search.matches.is_empty() && !next.search.filter_active);
        assert_eq!(next.selected_hash().as_deref(), Some(selected.as_str()));
        assert_eq!(next.visible.len(), app.commits.len(), "no filter on the list");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn session_puts_the_user_back_where_they_were() {
        let (mut app, dir) = fixture("session-round");
        // The commit list: a search with its filter on, a selected commit.
        app.open_search();
        app.search.values[SearchField::Quick.index()] = "topic".into();
        app.execute_search();
        assert!(app.search.matches.len() >= 3, "{:?}", app.status_message);
        app.toggle_search_filter();
        app.move_search_match(true);
        select(&mut app, "topic one");
        let selected = hash_of(&app, "topic one");
        // The branches lists: a sort, a filter, a selection in two of them.
        press(&mut app, '2');
        let refs = app.refs.as_mut().unwrap();
        refs.sort = RefSort::Name;
        refs.filter = "o".into();
        refs.rebuild_rows();
        refs.select_named(Some("refs/heads/topic"));
        press(&mut app, '3');
        app.refs.as_mut().unwrap().select_named(Some("refs/tags/v2"));
        // A commit message typed and left.
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        press(&mut app, '4');
        app.staging.as_mut().unwrap().commit_msg = "half a message".into();
        // Quit in the stashes view, on the second stash.
        press(&mut app, '5');
        press(&mut app, 'j');
        let stash = app.stash.as_ref().unwrap().selected().unwrap().hash.clone();

        let saved = app.capture_session();
        assert_eq!((saved.view, saved.version), (6, VERSION));
        assert_eq!(saved.selected_commit.as_deref(), Some(selected.as_str()));
        assert_eq!(saved.refs.sort, "name");
        assert_eq!(saved.refs.local.as_deref(), Some("refs/heads/topic"));
        assert_eq!(saved.refs.tags.as_deref(), Some("refs/tags/v2"));
        assert!(saved.search.executed && saved.search.filter && saved.search.match_pos == 1);
        assert_eq!(saved.commit_draft, "half a message", "kept when staging was left");
        app.save_session();
        assert!(dir.join(".git/ghh/session.json").exists());
        let on_disk = Session::load(&dir).unwrap();
        assert!(!on_disk.stamp.is_empty() && on_disk.saved_at > 0, "stamped when written");
        assert_eq!(
            Session {
                stamp: String::new(),
                saved_at: 0,
                ..on_disk
            },
            saved
        );

        // The next start.
        let mut next = started(&dir);
        next.restore_session();
        // At once: the view with its selection, the inputs, the memos.
        assert_eq!(next.current_view(), Some(6));
        assert_eq!(next.stash.as_ref().unwrap().selected().unwrap().hash, stash);
        assert_eq!(next.search.values[SearchField::Quick.index()], "topic");
        assert!(next.search.matches.is_empty(), "the search waits for the history");
        // When the history is in: the list as it was left.
        next.maybe_restore_session_late();
        assert!(next.session_pending.is_none());
        assert_eq!(next.search.matches, app.search.matches);
        assert!(next.search.filter_active);
        assert_eq!(next.search.match_pos, 1);
        assert_eq!(next.selected_hash().as_deref(), Some(selected.as_str()));
        assert_eq!(next.current_view(), Some(6), "still the view that was left");
        assert_eq!(next.status_message.as_deref(), Some("Session restored."));
        // The branches lists remember, each its own selection.
        press(&mut next, '2');
        let refs = next.refs.as_ref().unwrap();
        assert_eq!((refs.sort, refs.filter.as_str()), (RefSort::Name, "o"));
        assert_eq!(refs.selected().unwrap().full_name, "refs/heads/topic");
        press(&mut next, '3');
        assert_eq!(next.refs.as_ref().unwrap().selected().unwrap().full_name, "refs/tags/v2");
        // The message is there when staging opens.
        next.initial_history_loader_rx = None;
        next.history_loading = false;
        press(&mut next, '4');
        assert_eq!(next.staging.as_ref().unwrap().commit_msg, "half a message");
        // Saved again right away, it is the same session.
        press(&mut next, '5');
        press(&mut next, 'j');
        assert_eq!(next.capture_session(), saved);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A repository where every Files column has two files to pick from:
    /// the commits "pair one" and "pair two" on main, and two stashes.
    fn picks_fixture(name: &str) -> std::path::PathBuf {
        let dir = repo(name);
        let write = |text: &str| {
            for file in ["x.txt", "y.txt"] {
                std::fs::write(dir.join(file), format!("{text}\n")).unwrap();
            }
        };
        for n in ["one", "two"] {
            write(n);
            run(&dir, &["add", "."]);
            run(&dir, &["commit", "-qm", &format!("pair {n}")]);
        }
        for n in ["stash 1", "stash 2"] {
            write(n);
            run(&dir, &["stash", "-q"]);
        }
        dir
    }

    /// One turn of the main loop, as far as the picks need it.
    fn turn(app: &mut App) {
        app.maybe_poll_refs();
        app.maybe_poll_undo_changes();
        app.maybe_restore_session_late();
        app.restore_picked_files();
    }

    /// Turn the loop until `done`; the patches are read on threads.
    fn turn_until(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
        for _ in 0..2000 {
            turn(app);
            if done(app) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("never: {what}");
    }

    fn no_pick_waits(app: &App) -> bool {
        app.picks_pending.commit.is_none() && app.picks_pending.view.is_none()
    }

    /// The file picked in the Files column of the commit list's diff is
    /// picked again when the diff of that commit has been read; on
    /// another commit it is not.
    #[test]
    fn the_file_picked_in_the_commit_list_comes_back() {
        let dir = picks_fixture("session-pick-list");
        let mut app = started(&dir);
        app.show_commit_diff = true;
        select(&mut app, "pair one");
        app.load_selected_stats();
        app.select_files_path("y.txt");
        assert_eq!(app.picked_diff_path(), Some("y.txt"));
        let saved = app.capture_session();
        let pick = PickedFile {
            of: hash_of(&app, "pair one"),
            path: "y.txt".into(),
        };
        assert_eq!((saved.commit_file.as_ref(), saved.view_file.as_ref()), (Some(&pick), None));
        app.save_session();

        let mut next = started(&dir);
        next.show_commit_diff = true;
        next.restore_session();
        turn(&mut next);
        assert_eq!(next.selected_hash(), Some(pick.of.clone()));
        assert_eq!(next.picked_diff_path(), None, "the diff is not read yet");
        // Closed before the diff was read: the pick is not lost.
        assert_eq!(next.capture_session().commit_file.as_ref(), Some(&pick));
        next.load_selected_stats();
        turn(&mut next);
        assert_eq!(next.picked_diff_path(), Some("y.txt"));
        assert_eq!(next.commit_diff_scroll, 0);
        assert!(no_pick_waits(&next));
        // All files by hand: nothing picks the file again.
        next.select_files_row(0);
        turn(&mut next);
        assert_eq!(next.picked_diff_path(), None);

        // The user on another commit before the diff is there: its files stay.
        let mut moved = started(&dir);
        moved.show_commit_diff = true;
        moved.restore_session();
        turn(&mut moved);
        select(&mut moved, "pair two");
        moved.load_selected_stats();
        turn(&mut moved);
        assert_eq!(moved.picked_diff_path(), None);
        assert!(no_pick_waits(&moved));
        select(&mut moved, "pair one");
        moved.load_selected_stats();
        turn(&mut moved);
        assert_eq!(moved.picked_diff_path(), None, "dropped, not kept for a return");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The same in the Stashes view and the Undo list. A file the patch
    /// no longer has leaves all files shown.
    #[test]
    fn the_file_picked_in_stashes_and_the_undo_list_comes_back() {
        let dir = picks_fixture("session-pick-stash");
        let mut app = started(&dir);
        press(&mut app, '5');
        press(&mut app, 'j');
        let stash = app.stash.as_mut().unwrap();
        stash.files.pick_path("y.txt", &mut stash.diff_scroll);
        let entry = stash.selected().unwrap().clone();
        let saved = app.capture_session();
        let pick = PickedFile {
            of: entry.hash.clone(),
            path: "y.txt".into(),
        };
        assert_eq!((saved.commit_file.as_ref(), saved.view_file.as_ref()), (None, Some(&pick)));
        app.save_session();

        let mut next = started(&dir);
        next.restore_session();
        turn(&mut next);
        let stash = next.stash.as_ref().unwrap();
        assert_eq!(stash.selected().unwrap().hash, entry.hash);
        assert_eq!((stash.files.picked_path(), stash.diff_scroll), (Some("y.txt"), 0));
        assert!(no_pick_waits(&next));
        assert_eq!(next.capture_session().view_file, saved.view_file);

        // The session names a file the stash does not have.
        let mut other = started(&dir);
        let gone = PickedFile {
            path: "gone.txt".into(),
            ..pick.clone()
        };
        other.restore_session_early(Session {
            view_file: Some(gone),
            ..saved.clone()
        });
        turn(&mut other);
        assert_eq!(other.stash.as_ref().unwrap().files.picked_path(), None);
        assert!(no_pick_waits(&other));

        // The undo list: the dropped stash, its changes read on a thread.
        app.execute_stash_drop(entry);
        press(&mut app, 'u');
        turn_until(&mut app, "the changes of the entry", |app| {
            app.undo_view.as_ref().is_some_and(|view| view.changes_shown())
        });
        let view = app.undo_view.as_mut().unwrap();
        view.files.pick_path("y.txt", &mut view.changes_scroll);
        let id = view.selected().unwrap().entry.id.clone();
        let saved = app.capture_session();
        let pick = PickedFile {
            of: id.clone(),
            path: "y.txt".into(),
        };
        assert_eq!(saved.view_file.as_ref(), Some(&pick));
        app.save_session();

        let mut next = started(&dir);
        next.restore_session();
        turn(&mut next);
        let view = next.undo_view.as_ref().unwrap();
        assert_eq!(view.selected().unwrap().entry.id, id);
        assert_eq!(view.files.picked_path(), None, "the changes are not read yet");
        assert_eq!(next.capture_session().view_file.as_ref(), Some(&pick));
        turn_until(&mut next, "the pick", no_pick_waits);
        assert_eq!(next.undo_view.as_ref().unwrap().files.picked_path(), Some("y.txt"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Branches: the pick belongs to a commit of the selected branch.
    /// The cursor of the commits pane goes to that commit, then the file
    /// is picked. A user who moves the cursor meanwhile keeps their place.
    #[test]
    fn the_file_picked_in_branches_comes_back_with_its_commit() {
        let dir = picks_fixture("session-pick-refs");
        let mut app = started(&dir);
        press(&mut app, '2');
        let on_main = |app: &App| {
            let refs = app.refs.as_ref().unwrap();
            refs.selected().unwrap().full_name == "refs/heads/main"
                && refs.preview_for.as_deref() == Some("refs/heads/main")
        };
        turn_until(&mut app, "the commits of main", on_main);
        let refs = app.refs.as_mut().unwrap();
        assert_eq!(refs.preview[1].subject, "pair one");
        let of = refs.preview[1].short_hash.clone();
        refs.select_commit_by(1);
        turn_until(&mut app, "the changes of pair one", |app| {
            app.refs.as_ref().unwrap().changes_shown()
        });
        let side = &mut app.refs.as_mut().unwrap().side;
        side.files.pick_path("y.txt", &mut side.changes_scroll);
        let saved = app.capture_session();
        let pick = PickedFile {
            of,
            path: "y.txt".into(),
        };
        assert_eq!(saved.view_file.as_ref(), Some(&pick));
        app.save_session();

        let mut next = started(&dir);
        next.restore_session();
        turn_until(&mut next, "the pick", no_pick_waits);
        let side = &next.refs.as_ref().unwrap().side;
        assert_eq!((side.selected, side.files.picked_path()), (1, Some("y.txt")));
        assert_eq!(side.changes_for.as_ref(), Some(&pick.of));

        // The turn that puts the cursor on the commit: its changes are
        // not read yet. The user goes back to the newest commit.
        let mut moved = started(&dir);
        moved.restore_session();
        turn_until(&mut moved, "the cursor on pair one", |app| {
            app.refs.as_ref().unwrap().side.selected == 1
        });
        assert!(!no_pick_waits(&moved));
        moved.refs.as_mut().unwrap().select_commit_by(-1);
        turn_until(&mut moved, "the changes of pair two", |app| {
            app.refs.as_ref().unwrap().changes_shown()
        });
        let side = &moved.refs.as_ref().unwrap().side;
        assert_eq!((side.selected, side.files.picked_path()), (0, None));
        assert!(no_pick_waits(&moved));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The merge view, collapsed merges, the order of the list and staging
    /// as the view need the history: they come in the second step.
    #[test]
    fn session_restores_what_needs_the_history() {
        let (mut app, dir) = fixture("session-late");
        let merge = hash_of(&app, "merge topic");
        select(&mut app, "merge topic");
        app.drill_into_selected();
        assert_eq!(app.drill_stack.len(), 1);
        select(&mut app, "topic two");
        let inside = hash_of(&app, "topic two");
        let mut saved = app.capture_session();
        assert_eq!(saved.merge_views, std::slice::from_ref(&merge));
        saved.view = 5;
        saved.commit_order = "date".into();
        saved.commit_draft = "draft".into();
        saved.save(&dir);

        let mut next = started(&dir);
        next.restore_session();
        assert_eq!(next.current_view(), Some(5), "staging opens at once: only a commit waits");
        // The other order is another load of the list: asked for, and the
        // rest follows when that load is in.
        next.maybe_restore_session_late();
        assert_eq!(next.commit_sort.label(), "date");
        assert!(next.history_loading && next.session_pending.is_some());
        next.initial_history_loader_rx = None;
        next.history_loading = false;
        let commits = git::load_commits(&dir, next.commit_sort).unwrap();
        next.replace_commits(commits);
        next.maybe_restore_session_late();
        assert_eq!(next.drill_stack.len(), 1);
        assert_eq!(next.drill_stack[0].merge_hash, merge);
        assert_eq!(next.selected_hash().as_deref(), Some(inside.as_str()));
        assert_eq!(next.current_view(), Some(5));
        assert_eq!(next.staging.as_ref().unwrap().commit_msg, "draft");

        // A collapsed merge, outside of a merge view.
        let mut collapsed = Session {
            version: VERSION,
            view: 1,
            collapsed_merges: vec![merge.clone(), "0".repeat(40)],
            ..Default::default()
        };
        collapsed.save(&dir);
        let mut next = started(&dir);
        let rows = next.visible.len();
        next.restore_session();
        next.maybe_restore_session_late();
        assert!(next.collapsed_merges.contains(&merge));
        assert_eq!(next.collapsed_merges.len(), 1, "a merge that is gone is dropped");
        assert!(next.visible.len() < rows, "its branch is folded away");

        // What is gone falls back, the rest comes, and it is said once.
        collapsed.collapsed_merges.clear();
        collapsed.selected_commit = Some("1".repeat(40));
        collapsed.merge_views = vec!["2".repeat(40)];
        collapsed.view = 7;
        collapsed.save(&dir);
        let mut next = started(&dir);
        next.restore_session();
        // The load ended in the same turn: how long it took stays, last.
        next.status_message = Some("Full history loaded in 0.10s: 3 commits.".into());
        next.maybe_restore_session_late();
        assert_eq!(next.current_view(), Some(7));
        assert!(next.drill_stack.is_empty());
        assert_eq!(
            next.status_message.as_deref(),
            Some(
                "Session restored. No longer there: the merge view, the selected commit. \
                 Full history loaded in 0.10s: 3 commits."
            )
        );
        let metrics = next.drain_perf_metrics();
        assert!(metrics.iter().any(|(name, _)| *name == "startup.session.restore_late"));

        // A search with a file pattern over the whole repository: run at
        // once on a small repository.
        let mut slow = Session {
            version: VERSION,
            view: 1,
            ..Default::default()
        };
        slow.search.values = vec![String::new(); SearchField::ALL.len()];
        slow.search.values[SearchField::File.index()] = "a.txt".into();
        slow.search.executed = true;
        slow.search.full_history = true;
        slow.save(&dir);
        let mut next = started(&dir);
        next.restore_session();
        next.maybe_restore_session_late();
        let at_once = next.search.matches.clone();
        assert!(!at_once.is_empty());
        assert_eq!(next.search.values[SearchField::File.index()], "a.txt");
        // On a large one git works beside the UI: nothing yet, the
        // result comes later with the filter of the session, and the
        // selected commit stays selected when it is a match.
        slow.search.filter = true;
        slow.selected_commit = Some(next.commits[*at_once.last().unwrap()].hash.clone());
        slow.save(&dir);
        let mut next = started(&dir);
        next.file_search_background_from = 0;
        next.restore_session();
        next.maybe_restore_session_late();
        assert!(next.search.matches.is_empty());
        assert!(next.file_search_job.is_some());
        assert!(!next.status_message.as_deref().unwrap_or("").contains("/ Enter runs it"));
        finish_file_search(&mut next);
        assert_eq!(next.search.matches, at_once);
        assert!(next.search.filter_active);
        assert_eq!(next.selected_commit().map(|c| &c.hash), slow.selected_commit.as_ref());

        // No file, a broken file, a file of another version: no session.
        std::fs::write(dir.join(".git/ghh/session.json"), "{ not json").unwrap();
        assert_eq!(Session::load(&dir), None);
        std::fs::write(dir.join(".git/ghh/session.json"), "{\"version\": 99, \"view\": 6}").unwrap();
        assert_eq!(Session::load(&dir), None);
        let mut next = started(&dir);
        next.restore_session();
        assert!(next.session_pending.is_none() && next.current_view() == Some(1));
        std::fs::remove_file(dir.join(".git/ghh/session.json")).unwrap();
        assert_eq!(Session::load(&dir), None);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Several ghh on one repository: the first to exit saves; one that
    /// would replace a session saved in between asks first, and without
    /// an answer it does not replace it.
    #[test]
    fn a_session_saved_by_another_ghh_is_not_replaced_unasked() {
        let (_, dir) = fixture("session-two");
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let begin = |dir: &Path| {
            let mut app = started(dir);
            app.begin_session(true, false);
            app
        };
        let stamp = |dir: &Path| Session::load(dir).map(|session| session.stamp);

        // Two start from the same (no) session.
        let mut one = begin(&dir);
        let mut two = begin(&dir);
        assert_ne!(
            one.session_guard.as_ref().unwrap().instance,
            two.session_guard.as_ref().unwrap().instance
        );
        assert!(one.session_conflict().is_none());
        // The first to exit: nobody saved in between, no question.
        press(&mut one, '5');
        assert!(one.process_key(key(KeyCode::Char('q'))), "quits at once");
        assert_eq!(one.save_session_guarded(), SessionSave::Written);
        let first = stamp(&dir).unwrap();
        assert!(first.starts_with(&one.session_guard.as_ref().unwrap().instance));

        // The second: asked on q, keeping the other preselected.
        assert!(two.session_conflict().is_some());
        assert!(!two.process_key(key(KeyCode::Char('q'))));
        let choice = two.ref_choice.clone().expect("the question");
        assert_eq!(choice.title, "Quit");
        let text = choice.lines.join("\n");
        assert!(text.contains("Another ghh saved its session"), "{text}");
        assert!(text.contains("just now (view: Stashes)."), "{text}");
        assert_eq!(choice.selected, 0);
        assert!(choice.options[0].label.starts_with("Quit, keep the other session"));
        assert!(choice.options[1].label.starts_with("Quit, save this session"));
        assert!(choice.options[2].label.starts_with("Cancel"));
        // Cancel: still running, not answered.
        two.ref_choice.as_mut().unwrap().selected = 2;
        assert!(!two.process_key(key(KeyCode::Enter)));
        assert!(matches!(two.mode(), Mode::Normal));
        assert_eq!(two.session_guard.as_ref().unwrap().answer, None);
        // Keep the other: quits, and the file is the first one's.
        assert!(!two.process_key(key(KeyCode::Char('q'))));
        assert!(two.process_key(key(KeyCode::Enter)), "the answer quits");
        assert_eq!(two.save_session_guarded(), SessionSave::KeptOther);
        assert_eq!(stamp(&dir).as_deref(), Some(first.as_str()));
        assert!(Session::load_previous(&dir).is_none());

        // One that started from that session is its descendant: no question.
        let mut three = begin(&dir);
        assert_eq!(three.current_view(), Some(6), "restored");
        let mut four = begin(&dir);
        press(&mut three, 'u');
        assert!(three.process_key(key(KeyCode::Char('q'))));
        assert_eq!(three.save_session_guarded(), SessionSave::Written);
        let third = stamp(&dir).unwrap();
        assert_ne!(third, first);

        // An exit that cannot ask (Ctrl+C, a closed terminal): the other
        // session stays.
        assert!(four.process_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)));
        assert!(four.ref_choice.is_none(), "not asked");
        assert_eq!(four.save_session_guarded(), SessionSave::KeptOther);
        assert_eq!(stamp(&dir).as_deref(), Some(third.as_str()));

        // "Save this session": it replaces the other, which is kept as the
        // previous one — and that question stands in for confirm_quit's.
        let mut five = begin(&dir);
        let mut six = begin(&dir);
        six.confirm_quit = true;
        press(&mut five, '2');
        assert_eq!(five.save_session_guarded(), SessionSave::Written);
        let fifth = stamp(&dir).unwrap();
        press(&mut six, '3');
        assert!(!six.process_key(key(KeyCode::Char('q'))));
        assert_eq!(six.ref_choice.as_ref().unwrap().title, "Quit", "one question, not two");
        six.ref_choice.as_mut().unwrap().selected = 1;
        assert!(six.process_key(key(KeyCode::Enter)));
        assert_eq!(six.save_session_guarded(), SessionSave::Replaced);
        assert_eq!(Session::load(&dir).unwrap().view, 4);
        let previous = Session::load_previous(&dir).expect("kept");
        assert_eq!((previous.stamp.as_str(), previous.view), (fifth.as_str(), 2));
        // `--previous-session` starts from it.
        let mut back = started(&dir);
        back.begin_session(true, true);
        assert_eq!(back.current_view(), Some(2));

        // The setting answers instead of the user.
        let last = stamp(&dir).unwrap();
        let mut keeper = begin(&dir);
        let mut winner = begin(&dir);
        let mut other = begin(&dir);
        assert_eq!(other.save_session_guarded(), SessionSave::Written);
        let others = stamp(&dir).unwrap();
        assert_ne!(others, last);
        keeper.settings.resolved.session_conflict = Some("keep".into());
        assert!(keeper.process_key(key(KeyCode::Char('q'))), "no question");
        assert_eq!(keeper.save_session_guarded(), SessionSave::KeptOther);
        winner.settings.resolved.session_conflict = Some("overwrite".into());
        assert!(winner.process_key(key(KeyCode::Char('q'))), "no question");
        assert_eq!(winner.save_session_guarded(), SessionSave::Replaced);
        assert_eq!(Session::load_previous(&dir).unwrap().stamp, others);

        // Nothing readable on disk is nothing to protect.
        let mut late = begin(&dir);
        std::fs::write(dir.join(".git/ghh/session.json"), "{ half").unwrap();
        assert!(late.session_conflict().is_none());
        assert_eq!(late.save_session_guarded(), SessionSave::Written);
        std::fs::remove_file(dir.join(".git/ghh/session.json")).unwrap();
        assert_eq!(late.save_session_guarded(), SessionSave::Written);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The lock around check-and-write: held by another, the save waits a
    /// moment and gives up without writing; left by a dead one, it is
    /// taken over; and it is gone after every save.
    #[test]
    fn session_save_is_locked() {
        let (_, dir) = fixture("session-lock");
        let mut app = started(&dir);
        app.begin_session(true, false);
        let lock = dir.join(".git/ghh/session.lock");
        std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
        std::fs::write(&lock, "12345\n").unwrap();
        let waited = std::time::Instant::now();
        assert_eq!(app.save_session_guarded(), SessionSave::LockBusy);
        assert!(waited.elapsed() >= SessionLock::WAIT, "waited for it");
        assert!(waited.elapsed() < SessionLock::WAIT * 3, "and not for long");
        assert!(Session::load(&dir).is_none(), "nothing written");
        assert!(lock.exists(), "another's lock is not removed");
        // Older than the stale limit: its owner is gone.
        let old = std::time::SystemTime::now() - SessionLock::STALE * 2;
        std::fs::File::options()
            .write(true)
            .open(&lock)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert_eq!(app.save_session_guarded(), SessionSave::Written);
        assert!(Session::load(&dir).is_some());
        assert!(!lock.exists(), "released");
        // Many saves at once from as many ghh: one file, readable, and
        // exactly one of them wrote without replacing anybody.
        let together = std::sync::Arc::new(std::sync::Barrier::new(6));
        let handles: Vec<_> = (0..6)
            .map(|_| {
                let (dir, together) = (dir.clone(), together.clone());
                std::thread::spawn(move || {
                    let mut app = started(&dir);
                    app.begin_session(false, false);
                    // All have started from the same session before any exits.
                    together.wait();
                    app.save_session_guarded()
                })
            })
            .collect();
        let outcomes: Vec<SessionSave> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let written = outcomes.iter().filter(|o| **o == SessionSave::Written).count();
        assert_eq!(written, 1, "{outcomes:?}");
        assert!(outcomes.iter().all(|o| matches!(o, SessionSave::Written | SessionSave::KeptOther)), "{outcomes:?}");
        assert!(Session::load(&dir).is_some() && !lock.exists());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// An old lock in a folder that lets nothing be removed: quitting
    /// gives up after the wait and does not hang.
    #[cfg(unix)]
    #[test]
    fn a_lock_that_cannot_be_removed_is_given_up() {
        use std::os::unix::fs::PermissionsExt;
        let (_, dir) = fixture("session-lock-stuck");
        let mut app = started(&dir);
        app.begin_session(true, false);
        let lock = dir.join(".git/ghh/session.lock");
        let folder = lock.parent().unwrap();
        std::fs::create_dir_all(folder).unwrap();
        let old = std::time::SystemTime::now() - SessionLock::STALE * 2;
        std::fs::File::create(&lock).unwrap().set_modified(old).unwrap();
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o555)).unwrap();
        // root removes it all the same: nothing to see then.
        if std::fs::File::create(folder.join("probe")).is_err() {
            let waited = std::time::Instant::now();
            assert_eq!(app.save_session_guarded(), SessionSave::LockBusy);
            assert!(waited.elapsed() < SessionLock::WAIT * 3);
        }
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// `confirm_quit`: q asks, Ctrl+C does not, and off is as before.
    #[test]
    fn quit_asks_first_when_set() {
        let (mut app, dir) = fixture("session-quit");
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert!(app.process_key(key(KeyCode::Char('q'))), "off: q quits");

        app.confirm_quit = true;
        assert!(!app.process_key(key(KeyCode::Char('q'))));
        match app.mode() {
            Mode::Confirm(action @ ConfirmAction::Quit, true) => {
                assert_eq!(action.prompt_lines(), ["Quit ghh?"]);
                assert!(!action.is_dangerous());
            }
            _ => panic!("no question"),
        }
        // No: back where it was, nothing quit.
        assert!(!app.process_key(key(KeyCode::Char('n'))));
        assert!(matches!(app.mode(), Mode::Normal));
        // Yes (preselected): Enter quits.
        assert!(!app.process_key(key(KeyCode::Char('q'))));
        assert!(app.process_key(key(KeyCode::Enter)));
        // From another view the same question.
        let mut app = started(&dir);
        app.confirm_quit = true;
        press(&mut app, '5');
        assert!(!app.process_key(key(KeyCode::Char('q'))));
        assert!(matches!(app.mode(), Mode::Confirm(ConfirmAction::Quit, _)));
        // q on the question is a yes.
        assert!(app.process_key(key(KeyCode::Char('q'))));
        // Ctrl+C is never asked about.
        let mut app = started(&dir);
        app.confirm_quit = true;
        assert!(app.process_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    // ── Views over a reload and a rewrite (G-0028) ───────────────────────

    /// main: root - main two - merge topic; topic: one, two, merge sub;
    /// sub: sub one. An app on it, two views deep, each view and the
    /// whole list with a search of its own; a merge collapsed outside.
    fn two_views_deep(name: &str) -> (App, std::path::PathBuf) {
        use crate::git::refs::testing::commit;
        let dir = repo(name);
        run(&dir, &["checkout", "-q", "topic"]);
        run(&dir, &["checkout", "-q", "-b", "sub"]);
        commit(&dir, "s.txt", "sub one");
        run(&dir, &["checkout", "-q", "topic"]);
        run(&dir, &["merge", "-q", "--no-ff", "sub", "-m", "merge sub"]);
        run(&dir, &["checkout", "-q", "main"]);
        run(&dir, &["merge", "-q", "--no-ff", "topic", "-m", "merge topic"]);
        let mut app = started(&dir);
        search(&mut app, "topic");
        select(&mut app, "merge topic");
        app.drill_into_selected();
        search(&mut app, "sub");
        select(&mut app, "merge sub");
        app.drill_into_selected();
        assert_eq!(app.drill_stack.len(), 2, "{:?}", app.status_message);
        search(&mut app, "one");
        (app, dir)
    }

    /// Search the view shown for a message; it has matches.
    fn search(app: &mut App, text: &str) {
        app.open_search();
        app.search.values[SearchField::Message.index()] = text.into();
        app.execute_search();
        assert!(!app.search.matches.is_empty(), "{text}: {:?}", app.search.notice);
    }

    /// What is typed in the search of the view shown, and the messages
    /// of its matches. Not their indices: a rewrite shifts those.
    fn found(app: &App) -> (String, Vec<String>) {
        (
            app.search.values[SearchField::Message.index()].clone(),
            (app.search.matches.iter())
                .map(|idx| app.commits[*idx].message.clone())
                .collect(),
        )
    }

    /// Turns of the main loop until the reload is in and its views are back.
    fn wait_for_reload(app: &mut App) {
        let started = std::time::Instant::now();
        while app.history_loading || app.session_pending.is_some() {
            app.maybe_finish_history_load();
            assert!(started.elapsed().as_secs() < 30, "the reload did not end");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    /// The views of `two_views_deep`, from the innermost out; `inner`:
    /// the message of the one match of the innermost search.
    fn assert_two_views_deep(app: &mut App, inner: &str) {
        assert_eq!(app.drill_stack.len(), 2, "{:?}", app.status_message);
        assert_eq!(found(app), ("one".into(), vec![inner.to_string()]));
        app.drill_back();
        assert_eq!(found(app).0, "sub");
        assert!(!app.search.matches.is_empty());
        app.drill_back();
        assert_eq!(found(app).0, "topic");
        assert!(!app.search.matches.is_empty());
    }

    /// `r` and `o` inside a merge view two deep: the same views, the
    /// search of each, the selected commit. The status is the one of the
    /// load: nothing was lost.
    #[test]
    fn a_reload_keeps_the_merge_views_and_their_searches() {
        for other_order in [false, true] {
            let (mut app, dir) = two_views_deep(&format!("reload-views-{other_order}"));
            select(&mut app, "sub one");
            match other_order {
                true => app.toggle_commit_sort(),
                false => app.reload_repo(),
            }
            assert!(app.history_loading && app.drill_stack.is_empty());
            wait_for_reload(&mut app);
            let said = app.status_message.clone().unwrap_or_default();
            assert!(said.starts_with(crate::app::features::history_load::LOADED_PREFIX), "{said}");
            assert!(said.ends_with("commits."), "{said}");
            assert_eq!(app.selected_commit().map(|c| c.message.as_str()), Some("sub one"));
            assert_two_views_deep(&mut app, "sub one");
            let _ = std::fs::remove_dir_all(dir.parent().unwrap());
        }
    }

    /// A collapsed merge and the `z` filter of the whole list survive a
    /// reload too; a list with nothing of that is loaded as before.
    #[test]
    fn a_reload_keeps_collapsed_merges_and_the_filter() {
        let (mut app, dir) = fixture("reload-collapsed");
        let merge = hash_of(&app, "merge topic");
        select(&mut app, "merge topic");
        app.toggle_collapse();
        assert!(app.collapsed_merges.contains(&merge));
        app.reload_repo();
        wait_for_reload(&mut app);
        assert!(app.collapsed_merges.contains(&merge));

        app.toggle_collapse();
        search(&mut app, "topic");
        app.toggle_search_filter();
        let rows = app.visible.len();
        app.reload_repo();
        wait_for_reload(&mut app);
        assert!(app.filter_applies());
        assert_eq!(app.visible.len(), rows);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The user moves while the list loads again: their place is kept,
    /// and the status says why the views are not back.
    #[test]
    fn a_user_who_moved_during_a_reload_keeps_their_place() {
        let (mut app, dir) = two_views_deep("reload-moved");
        app.reload_repo();
        // The load by hand: a batch, a key, then the end.
        app.initial_history_loader_rx = None;
        let commits = git::load_commits(&dir, app.commit_sort).unwrap();
        app.apply_progressive_commits(commits, "startup.history.chunk.full.ui_apply");
        app.maybe_restore_session_late();
        assert!(!app.session_cursor_moved, "back on its commit: not moved");
        press(&mut app, 'k');
        let place = app.selected_hash();
        app.maybe_restore_session_late();
        app.history_loading = false;
        app.status_message = Some("Full history loaded in 0.10s: 7 commits.".into());
        app.maybe_restore_session_late();
        assert!(app.session_pending.is_none() && !app.session_from_reload);
        assert!(app.drill_stack.is_empty());
        assert_eq!(app.selected_hash(), place);
        assert_eq!(
            app.status_message.as_deref(),
            Some(
                "Full history loaded in 0.10s: 7 commits. \
                 Views and searches not put back: you moved in the list."
            )
        );
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The merge of the view is gone when the list is loaded again
    /// (reset outside ghh): the whole list, and the status says so.
    #[test]
    fn a_reload_without_the_merge_of_the_view_falls_back() {
        let (mut app, dir) = fixture("reload-merge-gone");
        select(&mut app, "merge topic");
        app.drill_into_selected();
        assert_eq!(app.drill_stack.len(), 1);
        run(&dir, &["reset", "-q", "--hard", "HEAD^"]);
        app.reload_repo();
        wait_for_reload(&mut app);
        assert!(app.drill_stack.is_empty());
        let said = app.status_message.clone().unwrap_or_default();
        assert!(said.contains("No longer there: the merge view"), "{said}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// An edit inside a merge view rewrites the merge of the view, and
    /// the merge of the view outside it: both have new hashes, and the
    /// user is still two views deep, on the edited commit.
    #[test]
    fn an_edit_inside_a_merge_view_stays_in_it() {
        let (mut app, dir) = two_views_deep("edit-in-view");
        let merges: Vec<String> = app.drill_stack.iter().map(|f| f.merge_hash.clone()).collect();
        select(&mut app, "sub one");
        app.enter_edit();
        app.edit.as_mut().unwrap().message = "sub one, edited".into();
        app.execute_save_edit();
        assert_eq!(
            app.status_message.as_deref(),
            Some("Commit modified successfully.")
        );
        assert_eq!(
            app.selected_commit().map(|c| c.message.as_str()),
            Some("sub one, edited")
        );
        let now: Vec<String> = app.drill_stack.iter().map(|f| f.merge_hash.clone()).collect();
        assert_eq!(now.len(), 2);
        assert!(now[0] != merges[0] && now[1] != merges[1], "rewritten merges");
        assert_eq!(
            [hash_of(&app, "merge topic"), hash_of(&app, "merge sub")],
            [now[0].clone(), now[1].clone()]
        );
        assert_two_views_deep(&mut app, "sub one, edited");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// An edit of a commit below a collapsed merge, in a filtered list: the
    /// merge has a new hash, is still collapsed, and the filter is on.
    #[test]
    fn an_edit_keeps_collapsed_merges_and_the_filter() {
        let (mut app, dir) = fixture("edit-collapsed");
        select(&mut app, "merge topic");
        app.toggle_collapse();
        let merge = hash_of(&app, "merge topic");
        search(&mut app, "main");
        app.toggle_search_filter();
        select(&mut app, "main two");
        let rows = app.visible.len();
        app.enter_edit();
        app.edit.as_mut().unwrap().message = "main two, edited".into();
        app.execute_save_edit();
        let now = hash_of(&app, "merge topic");
        assert_ne!(now, merge);
        assert_eq!(app.collapsed_merges.iter().collect::<Vec<_>>(), [&now]);
        assert!(app.filter_applies());
        assert_eq!(app.visible.len(), rows);
        assert_eq!(app.selected_commit().map(|c| c.message.as_str()), Some("main two, edited"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A squash inside a merge view: the commits below the range move
    /// up in the list, the merge of the view has a new hash, and the
    /// view is still the one of that merge.
    #[test]
    fn a_squash_inside_a_merge_view_stays_in_it() {
        let (mut app, dir) = fixture("squash-in-view");
        select(&mut app, "merge topic");
        app.drill_into_selected();
        search(&mut app, "topic");
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        select(&mut app, "topic two");
        app.enter_squash();
        app.handle_squash(key(KeyCode::Down));
        app.handle_squash(key(KeyCode::Char(' ')));
        let base = hash_of(&app, "topic two");
        let folded = vec![hash_of(&app, "topic one")];
        app.execute_squash_with_message(base, folded, "topic squashed".into());
        assert_eq!(
            app.status_message.as_deref(),
            Some("Squashed 1 commit successfully.")
        );
        assert_eq!(app.drill_stack.len(), 1);
        assert_eq!(app.drill_stack[0].merge_hash, hash_of(&app, "merge topic"));
        assert_eq!(
            app.selected_commit().map(|c| c.message.as_str()),
            Some("topic squashed")
        );
        // The header of the view is a match too.
        assert_eq!(
            found(&app),
            ("topic".into(), vec!["merge topic".into(), "topic squashed".into()])
        );
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A commit made in staging puts a row on top of the list: the
    /// collapsed merge below stays collapsed, the search is run again.
    /// A rewrite of a list with nothing to keep says nothing about it.
    #[test]
    fn a_rewrite_keeps_what_its_commits_still_name() {
        let (mut app, dir) = fixture("rewrite-keeps");
        let merge = hash_of(&app, "merge topic");
        select(&mut app, "merge topic");
        app.toggle_collapse();
        search(&mut app, "main");
        let before = found(&app);
        crate::git::refs::testing::commit(&dir, "n.txt", "newest");
        app.reload_after_rewrite("Committed.".into(), &Default::default(), None);
        assert_eq!(app.status_message.as_deref(), Some("Committed."));
        assert!(app.collapsed_merges.contains(&merge));
        assert_eq!(found(&app), before);
        // The matches are those of the new list, one row further down.
        assert!(app.search.matches.iter().all(|idx| app.commits[*idx].message.contains("main")));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

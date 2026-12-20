//! Details of commits read off the UI thread: change stats, author
//! e-mail, whole message and patch. Two worker threads read them. The
//! selected row always comes first and has a thread that reads nothing
//! else; the other thread reads the rows around the cursor (at start
//! `preload_diffs` of them, afterwards `READ_AHEAD` each side), without
//! what takes long: a very long patch is left out, and binary files get
//! their sizes and pictures only when their commit is selected.
//! Results come back over a channel and are put into the caches once per
//! turn of the main loop, so a key never waits for a diff.

use crate::app::App;
use crate::app::CommitDiffFile;
use crate::app::features::working_tree::WORKING_TREE_KEY;
use crate::app::models::{VisibleRow, parse_diff_files};
use crate::git;
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

// ── The numbers of the reading in the background, all in one place ──────────

/// Rows read when the settings say nothing (`preload_diffs`).
const PRELOAD_DEFAULT: usize = 50;
/// Rows kept read on each side of the cursor once it rests.
const READ_AHEAD: usize = 20;
/// How long the cursor must rest before the rows around it are asked
/// for. The selected row is asked for at once.
pub(crate) const READ_AHEAD_REST: Duration = Duration::from_millis(150);
/// A patch longer than this is not read ahead, to keep the reading
/// ahead quick and the cache small. It is read when it is selected.
const READ_AHEAD_MAX_LINES: usize = 40_000;
/// Patches the cache keeps; over it, those farthest from the cursor go.
const KEEP_COMMITS: usize = 400;
/// Patch lines the cache keeps, all commits together.
const KEEP_LINES: usize = 400_000;
/// The longest the UI thread spends on taking results in one turn.
const MERGE_BUDGET: Duration = Duration::from_millis(4);

/// What the workers are asked for. The UI thread overwrites it: there is
/// no queue to work off when the cursor has moved on.
#[derive(Default)]
struct Wanted {
    /// The row under the cursor: read first, and whole.
    selected: Option<String>,
    /// Rows near the cursor, nearest first.
    around: VecDeque<String>,
    /// How many of the workers are reading a commit.
    busy: usize,
    /// The app is gone: the workers end.
    closed: bool,
}

/// The request and what wakes the worker when it changed.
#[derive(Default)]
struct Shared {
    wanted: Mutex<Wanted>,
    wake: Condvar,
}

impl Wanted {
    /// The next commit to read and whether it is read whole: the
    /// selected row before any other. `ahead`: this worker also reads
    /// the rows around the cursor; the other one keeps itself free for
    /// the selected row.
    fn take(&mut self, ahead: bool) -> Option<(String, bool)> {
        match self.selected.take() {
            Some(hash) => Some((hash, true)),
            None if ahead => self.around.pop_front().map(|hash| (hash, false)),
            None => None,
        }
    }

    /// Nothing is asked for and nothing is being read.
    fn idle(&self) -> bool {
        self.selected.is_none() && self.around.is_empty() && self.busy == 0
    }
}

impl Shared {
    /// The request; a panic of the other thread does not lock it away.
    fn wanted(&self) -> MutexGuard<'_, Wanted> {
        self.wanted.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One commit as the worker read it. `None` in a field: not read (a git
/// error, or a patch that is not read ahead).
struct Loaded {
    hash: String,
    stats: Option<git::CommitStats>,
    author_email: Option<String>,
    full_message: Option<String>,
    /// The patch, and its files in patch order.
    patch: Option<(Vec<String>, Vec<CommitDiffFile>)>,
    /// The patch was read ahead and its binary files are not described.
    pending: bool,
    took: Duration,
}

/// The worker threads as the app holds them. Dropping it ends them.
struct Worker {
    shared: Arc<Shared>,
    results: Receiver<Loaded>,
}

impl Worker {
    /// `None` when the system gives no thread: the app then reads on the
    /// UI thread, as it did before there was a worker.
    fn start(repo_path: PathBuf) -> Option<Self> {
        let shared = Arc::new(Shared::default());
        let (tx, results) = mpsc::channel();
        // Dropped when this returns early: the thread that did start ends.
        let worker = Self { shared, results };
        // The first reads only the selected row: it is never held up by
        // a row read ahead. The second reads ahead, and the selected row
        // too when the first is still on the one before.
        for (name, ahead) in [("ghh-details", false), ("ghh-details-ahead", true)] {
            let (shared, tx, repo_path) =
                (Arc::clone(&worker.shared), tx.clone(), repo_path.clone());
            std::thread::Builder::new()
                .name(name.into())
                .spawn(move || {
                    while let Some((hash, whole)) = next_wanted(&shared, ahead) {
                        let loaded = read(&repo_path, hash, whole);
                        let gone = tx.send(loaded).is_err();
                        shared.wanted().busy -= 1;
                        if gone {
                            return;
                        }
                    }
                })
                .ok()?;
        }
        Some(worker)
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.shared.wanted().closed = true;
        self.shared.wake.notify_all();
    }
}

/// Sleep until there is something for this worker to read (`Wanted::take`).
/// `None`: the app is gone.
fn next_wanted(shared: &Shared, ahead: bool) -> Option<(String, bool)> {
    let mut wanted = shared.wanted();
    loop {
        if wanted.closed {
            return None;
        }
        if let Some(next) = wanted.take(ahead) {
            wanted.busy += 1;
            return Some(next);
        }
        wanted = shared
            .wake
            .wait(wanted)
            .unwrap_or_else(PoisonError::into_inner);
    }
}

/// Read one commit. A git error becomes the line the diff pane shows,
/// as it does when the UI thread reads.
fn read(repo_path: &std::path::Path, hash: String, whole: bool) -> Loaded {
    let started = Instant::now();
    let limit = (!whole).then_some(READ_AHEAD_MAX_LINES);
    let with_files = |lines: Vec<String>| {
        let files = parse_diff_files(&lines);
        (lines, files)
    };
    let mut loaded = match git::get_commit_details(repo_path, &hash, limit) {
        Ok(details) => Loaded {
            stats: Some(details.stats),
            author_email: Some(details.author_email),
            full_message: Some(details.full_message),
            patch: (details.diff).map(|diff| with_files(diff.lines().map(String::from).collect())),
            pending: details.binaries_pending,
            hash,
            took: Duration::ZERO,
        },
        Err(e) => Loaded {
            stats: None,
            author_email: None,
            full_message: None,
            patch: Some(with_files(vec![format!("Error loading diff: {e}")])),
            pending: false,
            hash,
            took: Duration::ZERO,
        },
    };
    loaded.took = started.elapsed();
    loaded
}

/// What the app keeps about the reading in the background.
pub(crate) struct Preload {
    /// `None`: no thread could be started, or a test took it away.
    worker: Option<Worker>,
    /// The selected row the worker was asked for and has not answered.
    asked: Option<String>,
    /// Commits whose patch is too long to read ahead: not asked for
    /// again as a row near the cursor.
    skipped: HashSet<String>,
    /// Commits whose patch in the cache was read ahead with binary
    /// files: shown as it is, and read again, with sizes and pictures,
    /// when the commit is selected.
    pending: HashSet<String>,
    /// The row the cursor rested on last: which way it moves.
    last_row: usize,
    /// A preload at start that is under way: when it began, and the
    /// commits and patch lines taken since.
    report: Option<(Instant, usize, usize)>,
}

impl Preload {
    pub(crate) fn start(repo_path: PathBuf) -> Self {
        Self {
            worker: Worker::start(repo_path),
            asked: None,
            skipped: HashSet::new(),
            pending: HashSet::new(),
            last_row: 0,
            report: None,
        }
    }

    /// Take the worker away, for a test of the app without one.
    #[cfg(test)]
    pub(crate) fn stop(&mut self) {
        self.worker = None;
    }
}

/// Rows around `cursor` for the start: nearest first, both sides in
/// turn, `count` of them at most.
fn rows_at_start(cursor: usize, rows: usize, count: usize) -> Vec<usize> {
    (1..=rows)
        .flat_map(|step| [cursor.checked_add(step), cursor.checked_sub(step)])
        .flatten()
        .filter(|row| *row < rows)
        .take(count)
        .collect()
}

/// Rows around `cursor` while the user walks: the side the cursor moves
/// to first, nearest first, then the other side.
fn rows_ahead(cursor: usize, rows: usize, down: bool) -> Vec<usize> {
    let below = (1..=READ_AHEAD).filter_map(|step| cursor.checked_add(step));
    let above = (1..=READ_AHEAD).filter_map(|step| cursor.checked_sub(step));
    let ordered: Vec<usize> = match down {
        true => below.chain(above).collect(),
        false => above.chain(below).collect(),
    };
    ordered.into_iter().filter(|row| *row < rows).collect()
}

// ── App impl: what is asked of the worker ────────────────

impl App {
    /// How many rows are read at start (`preload_diffs`); 0: nothing is
    /// read but the selected row.
    fn preload_count(&self) -> usize {
        (self.settings.resolved.preload_diffs).unwrap_or(PRELOAD_DEFAULT)
    }

    /// Hash of the commit a row of the list shows, if it shows one.
    fn hash_at_row(&self, row: usize) -> Option<&str> {
        match self.visible.get(row)? {
            VisibleRow::Commit { idx, .. } | VisibleRow::DrillHeader { idx, .. } => {
                Some(self.commits.get(self.display_idx(*idx))?.hash.as_str())
            }
            VisibleRow::CollapsedBranch { .. } | VisibleRow::WorkingTree => None,
        }
    }

    /// Ask the worker for the selected commit, before anything else it
    /// has to do, when something about it is not known yet. False: there
    /// is no worker, or the cursor is not on a commit — the caller reads
    /// on the UI thread (`load_selected_stats`).
    pub(crate) fn request_selected_details(&mut self) -> bool {
        let Some(worker) = self.preload.worker.as_ref() else {
            return false;
        };
        let Some(commit) = self.selected_commit() else {
            return false;
        };
        let known = self.stats_cache.contains_key(&commit.hash)
            && self.commit_diff_cache.contains_key(&commit.hash)
            && !self.preload.pending.contains(&commit.hash)
            && !commit.author_email.is_empty()
            && commit.full_message.is_some();
        // Asked already and no answer yet: one read is enough.
        if known || self.preload.asked.as_deref() == Some(commit.hash.as_str()) {
            return true;
        }
        let hash = commit.hash.clone();
        worker.shared.wanted().selected = Some(hash.clone());
        worker.shared.wake.notify_all();
        self.preload.asked = Some(hash);
        true
    }

    /// Ask the worker for these rows, in this order, after the selected
    /// one. What it was asked for before and has not read comes after
    /// them, so a preload under way is not cut short by a rest of the
    /// cursor. Returns how many commits the worker now has to read.
    fn request_details_of_rows(&mut self, rows: &[usize]) -> usize {
        let Some(worker) = self.preload.worker.as_ref() else {
            return 0;
        };
        let wanted_now = |hash: &str| {
            !self.commit_diff_cache.contains_key(hash) && !self.preload.skipped.contains(hash)
        };
        let mut around: VecDeque<String> = rows
            .iter()
            .filter_map(|row| self.hash_at_row(*row))
            .filter(|hash| wanted_now(hash))
            .map(str::to_string)
            .collect();
        let most = 2 * READ_AHEAD + self.preload_count();
        let mut wanted = worker.shared.wanted();
        for hash in std::mem::take(&mut wanted.around) {
            if around.len() >= most {
                break;
            }
            if wanted_now(&hash) && !around.contains(&hash) {
                around.push_back(hash);
            }
        }
        let asked = around.len();
        wanted.around = around;
        drop(wanted);
        worker.shared.wake.notify_all();
        asked
    }

    /// The list is there (a first page, a reload, a restored session):
    /// read the selected row and `preload_diffs` rows around it.
    pub(crate) fn preload_details(&mut self) {
        let count = self.preload_count();
        let cursor = self.list_state.selected().unwrap_or(0);
        self.request_selected_details();
        if count == 0 || self.preload.worker.is_none() {
            return;
        }
        let rows = rows_at_start(cursor, self.visible.len(), count);
        self.preload.last_row = cursor;
        if self.request_details_of_rows(&rows) > 0 {
            self.preload.report.get_or_insert((Instant::now(), 0, 0));
        }
    }

    /// The cursor rests: keep `READ_AHEAD` rows each side of it read.
    pub(crate) fn read_details_ahead(&mut self) {
        if self.preload_count() == 0 {
            return;
        }
        let cursor = self.list_state.selected().unwrap_or(0);
        let down = cursor >= self.preload.last_row;
        self.preload.last_row = cursor;
        let rows = rows_ahead(cursor, self.visible.len(), down);
        self.request_details_of_rows(&rows);
    }

    /// The commit the diff pane waits for, if any.
    pub(crate) fn details_being_read(&self) -> Option<&str> {
        self.preload.asked.as_deref()
    }

    // ── App impl: what the worker read ────────────────

    /// Once per main-loop turn: put what the worker read into the caches.
    pub(crate) fn maybe_finish_details(&mut self) {
        let started = Instant::now();
        let mut taken = 0usize;
        while let Some(loaded) =
            (self.preload.worker.as_ref()).and_then(|worker| worker.results.try_recv().ok())
        {
            self.take_details(loaded);
            taken += 1;
            if started.elapsed() >= MERGE_BUDGET {
                break;
            }
        }
        if taken == 0 {
            return;
        }
        self.drop_far_details();
        self.push_perf_metric("diff_preload.merge", started.elapsed());
        self.report_preload();
    }

    /// One commit from the worker into the caches. What is there already
    /// stays: the UI thread may have read it meanwhile. Only a patch
    /// read ahead with binary files gives way to the whole one.
    fn take_details(&mut self, loaded: Loaded) {
        self.push_perf_metric("diff_preload.read", loaded.took);
        if self.preload.asked.as_deref() == Some(loaded.hash.as_str()) {
            self.preload.asked = None;
            crate::events::note_timed(crate::app::features::debug_log::changes_of(&loaded.hash), loaded.took);
        }
        if let Some(stats) = loaded.stats {
            self.stats_cache.entry(loaded.hash.clone()).or_insert(stats);
        }
        if let Some(commit) =
            (self.commit_position(&loaded.hash)).and_then(|idx| self.commits.get_mut(idx))
        {
            if let Some(email) = loaded
                .author_email
                .filter(|_| commit.author_email.is_empty())
            {
                commit.author_email = email;
            }
            if commit.full_message.is_none() {
                commit.full_message = loaded.full_message;
            }
        }
        match loaded.patch {
            Some((lines, files)) => {
                if let Some(report) = self.preload.report.as_mut() {
                    report.1 += 1;
                    report.2 += lines.len();
                }
                let whole_for_pending =
                    !loaded.pending && self.preload.pending.remove(&loaded.hash);
                if whole_for_pending || !self.commit_diff_cache.contains_key(&loaded.hash) {
                    if loaded.pending {
                        self.preload.pending.insert(loaded.hash.clone());
                    }
                    self.commit_diff_file_cache
                        .insert(loaded.hash.clone(), files);
                    self.commit_diff_cache.insert(loaded.hash, lines);
                }
            }
            None => {
                self.preload.skipped.insert(loaded.hash);
            }
        }
        self.pick_searched_file();
    }

    /// Keep the patch cache within `KEEP_COMMITS` and `KEEP_LINES`: the
    /// commits farthest from the cursor go first. The selected row and
    /// the uncommitted changes stay whatever their size.
    fn drop_far_details(&mut self) {
        let lines: usize = self.commit_diff_cache.values().map(Vec::len).sum();
        if self.commit_diff_cache.len() <= KEEP_COMMITS && lines <= KEEP_LINES {
            return;
        }
        let cursor = self.selected_commit_index().unwrap_or(0);
        let selected = self.selected_diff_key().map(str::to_string);
        // A commit that is no longer in the list is the farthest of all.
        let mut far: Vec<(usize, String, usize)> = (self.commit_diff_cache.iter())
            .filter(|(hash, _)| *hash != WORKING_TREE_KEY && Some(*hash) != selected.as_ref())
            .map(|(hash, patch)| {
                let distance =
                    (self.commit_position(hash)).map_or(usize::MAX, |idx| idx.abs_diff(cursor));
                (distance, hash.clone(), patch.len())
            })
            .collect();
        far.sort_unstable();
        let (mut commits, mut lines) = (self.commit_diff_cache.len(), lines);
        while commits > KEEP_COMMITS || lines > KEEP_LINES {
            let Some((_, hash, size)) = far.pop() else {
                break;
            };
            self.commit_diff_cache.remove(&hash);
            self.commit_diff_file_cache.remove(&hash);
            self.preload.pending.remove(&hash);
            commits -= 1;
            lines -= size;
        }
    }

    /// Say once, in the log, that the preload at start is through: the
    /// worker has nothing left and everything it read is taken.
    fn report_preload(&mut self) {
        let Some((began, commits, lines)) = self.preload.report else {
            return;
        };
        let Some(worker) = self.preload.worker.as_ref() else {
            return;
        };
        let wanted = worker.shared.wanted();
        let idle = wanted.idle();
        drop(wanted);
        if !idle {
            return;
        }
        self.preload.report = None;
        let took = began.elapsed();
        tracing::info!(
            "diffs preloaded: {commits} commits, {lines} lines in {:.2}s",
            took.as_secs_f64()
        );
        self.push_perf_metric("startup.diff_preload", took);
        let s = if commits == 1 { "" } else { "s" };
        self.event_bus.timing(format!("changes of {commits} commit{s} near the cursor, read ahead"), took);
    }

    /// Wait until the worker has read all it was asked for, and take it.
    #[cfg(test)]
    pub(crate) fn settle_details(&mut self) {
        loop {
            let idle =
                (self.preload.worker.as_ref()).is_none_or(|worker| worker.shared.wanted().idle());
            // Asked after the look at the worker: nothing can arrive later.
            while let Some(loaded) =
                (self.preload.worker.as_ref()).and_then(|worker| worker.results.try_recv().ok())
            {
                self.take_details(loaded);
            }
            if idle {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        self.drop_far_details();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::refs::testing::{commit, repo, run};
    use std::path::Path;

    /// A repository with `count` more commits on main, newest `c<count>`,
    /// and an app on it with the history in and the cursor on the newest.
    fn app_on(name: &str, count: usize) -> (App, PathBuf) {
        let dir = repo(name);
        for n in 1..=count {
            commit(&dir, "a.txt", &format!("c{n}"));
        }
        (app_at(&dir), dir)
    }

    /// An app on the repository, the history in, the cursor on the newest.
    fn app_at(dir: &Path) -> App {
        let mut app = App::new(dir.to_path_buf(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        let commits = git::load_commits(dir, app.commit_sort).unwrap();
        app.replace_commits(commits);
        app.list_state.select(Some(0));
        app
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Hashes of the rows, top down.
    fn hashes(app: &App) -> Vec<String> {
        (0..app.visible.len())
            .filter_map(|row| app.hash_at_row(row).map(str::to_string))
            .collect()
    }

    /// The selected row is handed out before the rows around it, however
    /// long they have waited, and it alone is read whole. A newer
    /// selected row takes the place of one not yet read. The worker for
    /// the selected row takes nothing else.
    #[test]
    fn the_selected_row_is_read_first_and_only_the_newest_one() {
        let shared = Shared::default();
        shared.wanted().around = ["near".to_string(), "far".to_string()].into();
        shared.wanted().selected = Some("passed".into());
        shared.wanted().selected = Some("selected".into());
        assert_eq!(next_wanted(&shared, true), Some(("selected".into(), true)));
        assert_eq!(shared.wanted().busy, 1);
        assert_eq!(next_wanted(&shared, true), Some(("near".into(), false)));
        // The cursor moved meanwhile: its row again before the rest.
        shared.wanted().selected = Some("moved".into());
        assert_eq!(next_wanted(&shared, true), Some(("moved".into(), true)));

        assert_eq!(
            shared.wanted().take(false),
            None,
            "rows around: not for this worker"
        );
        assert!(!shared.wanted().idle());
        shared.wanted().selected = Some("again".into());
        assert_eq!(next_wanted(&shared, false), Some(("again".into(), true)));
        assert_eq!(next_wanted(&shared, true), Some(("far".into(), false)));
        shared.wanted().busy = 0;
        assert!(shared.wanted().idle());
        shared.wanted().closed = true;
        assert_eq!(next_wanted(&shared, true), None, "the app is gone");
    }

    /// At start: nearest first, both sides in turn, never outside the
    /// list. While walking: the side the cursor moves to, then the other.
    #[test]
    fn rows_are_asked_for_nearest_first() {
        assert_eq!(rows_at_start(0, 100, 5), [1, 2, 3, 4, 5]);
        assert_eq!(rows_at_start(10, 100, 5), [11, 9, 12, 8, 13]);
        assert_eq!(rows_at_start(2, 4, 50), [3, 1, 0]);
        assert_eq!(rows_at_start(0, 0, 50), [] as [usize; 0]);

        let down = rows_ahead(50, 1000, true);
        assert_eq!(down.len(), 2 * READ_AHEAD);
        assert_eq!(
            (down[0], down[READ_AHEAD - 1], down[READ_AHEAD]),
            (51, 70, 49)
        );
        let up = rows_ahead(50, 1000, false);
        assert_eq!((up[0], up[READ_AHEAD]), (49, 51));
        assert_eq!(rows_ahead(1, 3, true), [2, 0]);
    }

    /// `preload_diffs` rows around the cursor are read at start, the
    /// selected one too; 0 reads the selected one only.
    #[test]
    fn rows_around_the_cursor_are_read_at_start() {
        let (mut app, dir) = app_on("preload-start", 8);
        let rows = hashes(&app);
        app.settings.resolved.preload_diffs = Some(0);
        app.preload_details();
        app.settle_details();
        assert_eq!(app.commit_diff_cache.len(), 1, "the selected row only");
        assert!(app.commit_diff_cache.contains_key(&rows[0]));
        app.read_details_ahead();
        app.settle_details();
        assert_eq!(app.commit_diff_cache.len(), 1, "0: no reading ahead either");

        app.settings.resolved.preload_diffs = Some(3);
        app.list_state.select(Some(4));
        app.preload_details();
        app.settle_details();
        for row in [0, 3, 4, 5, 6] {
            assert!(app.commit_diff_cache.contains_key(&rows[row]), "row {row}");
        }
        assert_eq!(app.commit_diff_cache.len(), 5);
        assert!(app.stats_cache.contains_key(&rows[6]));
        let read = app.commit_position(&rows[6]).unwrap();
        assert!(app.commits[read].full_message.is_some());
        assert_eq!(app.commits[read].author_email, "t@t");

        // The cursor rests: the rows around it, as far as the list goes.
        app.read_details_ahead();
        app.settle_details();
        assert_eq!(app.commit_diff_cache.len(), rows.len());
        cleanup(&dir);
    }

    /// The end of the preload is said in the log, with its numbers.
    #[test]
    fn the_end_of_the_preload_is_reported_once() {
        let (mut app, dir) = app_on("preload-report", 3);
        app.preload_details();
        assert!(app.preload.report.is_some());
        let waited = Instant::now();
        while app.preload.report.is_some() && waited.elapsed() < Duration::from_secs(10) {
            app.maybe_finish_details();
            std::thread::sleep(Duration::from_millis(1));
        }
        let metrics = app.drain_perf_metrics();
        let count = |name: &str| metrics.iter().filter(|(metric, _)| *metric == name).count();
        assert_eq!(count("startup.diff_preload"), 1);
        assert_eq!(count("diff_preload.read"), app.commit_diff_cache.len());
        assert!(count("diff_preload.merge") >= 1);
        // The debug log has one row for all of them, not one for each.
        metrics.iter().for_each(|(name, _)| app.log_timing(name, Duration::from_millis(150)));
        let rows = app.event_bus.events().iter().map(|event| event.text(false));
        let rows: Vec<String> = rows.filter(|row| row.contains("read")).collect();
        assert_eq!(rows, [format!("changes of {} commits near the cursor, read ahead", app.commit_diff_cache.len())]);
        cleanup(&dir);
    }

    /// A patch too long for reading ahead is not kept and not asked for
    /// again as a neighbour; selected, it is read whole.
    #[test]
    fn a_long_patch_is_read_only_when_its_commit_is_selected() {
        let dir = repo("preload-long");
        std::fs::write(
            dir.join("long.txt"),
            "line\n".repeat(READ_AHEAD_MAX_LINES + 1),
        )
        .unwrap();
        run(&dir, &["add", "long.txt"]);
        commit(&dir, "a.txt", "long");
        let mut app = app_at(&dir);
        let rows = hashes(&app);
        app.list_state.select(Some(1));

        app.preload_details();
        app.settle_details();
        assert!(
            !app.commit_diff_cache.contains_key(&rows[0]),
            "too long to read ahead"
        );
        assert!(app.stats_cache[&rows[0]].lines_inserted > READ_AHEAD_MAX_LINES);
        assert!(app.preload.skipped.contains(&rows[0]));
        assert_eq!(app.request_details_of_rows(&[0]), 0, "not asked for again");

        app.list_state.select(Some(0));
        app.schedule_selected_stats_load();
        app.settle_details();
        assert!(app.commit_diff_cache[&rows[0]].len() > READ_AHEAD_MAX_LINES);
        cleanup(&dir);
    }

    /// A commit with a binary file is read ahead as git prints it, so its
    /// text is there at once; selected, it is read again and the file is
    /// described (size, picture).
    #[test]
    fn binary_files_are_described_when_their_commit_is_selected() {
        let dir = repo("preload-binary");
        std::fs::write(dir.join("data.bin"), [0u8, 1, 2, 0, 255]).unwrap();
        run(&dir, &["add", "data.bin"]);
        commit(&dir, "a.txt", "binary");
        let mut app = app_at(&dir);
        let rows = hashes(&app);
        app.list_state.select(Some(1));
        app.preload_details();
        app.settle_details();
        let has = |app: &App, text: &str| {
            (app.commit_diff_cache[&rows[0]].iter()).any(|line| line.contains(text))
        };
        assert!(
            has(&app, "Binary files ") && has(&app, "+binary"),
            "as git prints it"
        );
        assert!(app.preload.pending.contains(&rows[0]));

        app.list_state.select(Some(0));
        app.schedule_selected_stats_load();
        assert!(has(&app, "Binary files "), "shown meanwhile");
        app.settle_details();
        assert!(has(&app, "Binary file data.bin") && !has(&app, "Binary files "));
        assert!(app.preload.pending.is_empty());
        // Read again ahead: the whole patch stays.
        let ahead = read(&dir, rows[0].clone(), false);
        assert!(ahead.pending);
        app.take_details(ahead);
        assert!(has(&app, "Binary file data.bin"));
        assert!(app.preload.pending.is_empty());
        cleanup(&dir);
    }

    /// What the UI thread read meanwhile is not replaced by the worker's
    /// answer; an answer for a commit that left the list does no harm.
    #[test]
    fn an_answer_never_replaces_what_is_there() {
        let (mut app, dir) = app_on("preload-keep", 1);
        let hash = hashes(&app)[0].clone();
        app.commit_diff_cache
            .insert(hash.clone(), vec!["mine".into()]);
        app.stats_cache.insert(
            hash.clone(),
            git::CommitStats {
                files_added: 9,
                ..Default::default()
            },
        );
        app.preload.asked = Some(hash.clone());
        app.take_details(read(&dir, hash.clone(), true));
        assert_eq!(app.commit_diff_cache[&hash], ["mine"]);
        assert_eq!(app.stats_cache[&hash].files_added, 9);
        assert_eq!(app.preload.asked, None, "answered");

        let gone = read(&dir, "1".repeat(40), true);
        app.take_details(gone);
        let lines = &app.commit_diff_cache[&"1".repeat(40)];
        assert!(lines[0].starts_with("Error loading diff:"), "{lines:?}");
        cleanup(&dir);
    }

    /// Over the limits the patches farthest from the cursor go; the
    /// selected commit and the uncommitted changes stay.
    #[test]
    fn the_cache_keeps_what_is_near_the_cursor() {
        let (mut app, dir) = app_on("preload-far", 5);
        let rows = hashes(&app);
        app.list_state.select(Some(2));
        let fill = |app: &mut App, lines: usize| {
            for hash in rows.iter().map(String::as_str).chain([WORKING_TREE_KEY]) {
                app.commit_diff_cache
                    .insert(hash.into(), vec![String::new(); lines]);
                app.commit_diff_file_cache.insert(hash.into(), Vec::new());
            }
        };
        // Within the limits: nothing goes.
        fill(&mut app, 10);
        app.drop_far_details();
        assert_eq!(app.commit_diff_cache.len(), rows.len() + 1);

        // Too many lines for more than three patches: the nearest stay.
        fill(&mut app, KEEP_LINES / 4 + 1);
        app.drop_far_details();
        let mut kept: Vec<&str> = app.commit_diff_cache.keys().map(String::as_str).collect();
        kept.sort_unstable();
        let near = app
            .commit_diff_cache
            .keys()
            .filter(|hash| rows[1..4].contains(hash))
            .count();
        assert_eq!(kept.len(), 3, "{kept:?}");
        assert!(kept.contains(&rows[2].as_str()) && kept.contains(&WORKING_TREE_KEY));
        assert_eq!(near, 2, "the selected row and one beside it");
        assert_eq!(app.commit_diff_file_cache.len(), 3);

        // Too many commits: a commit that is not in the list goes first.
        app.commit_diff_cache.clear();
        for n in 0..=KEEP_COMMITS {
            app.commit_diff_cache.insert(format!("{n:040}"), Vec::new());
        }
        app.commit_diff_cache.insert(rows[4].clone(), Vec::new());
        app.drop_far_details();
        assert_eq!(app.commit_diff_cache.len(), KEEP_COMMITS);
        assert!(app.commit_diff_cache.contains_key(&rows[4]));
        cleanup(&dir);
    }

    /// The workers' threads end when the app lets go of them.
    #[test]
    fn the_worker_ends_with_the_app() {
        let worker = Worker::start(std::env::temp_dir()).unwrap();
        let shared = Arc::clone(&worker.shared);
        assert_eq!(Arc::strong_count(&shared), 4, "app, two threads, this test");
        drop(worker);
        let waited = Instant::now();
        while Arc::strong_count(&shared) > 1 && waited.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(Arc::strong_count(&shared), 1, "the threads are gone");
    }
}

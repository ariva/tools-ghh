//! Follows the repository while the commit list, the staging screen or the
//! Refs screen is shown: every few seconds one background reading (`git::repo_snapshot`) is
//! compared with what is on screen. Working tree and label changes are
//! applied; a moved HEAD only raises a notice, the list is reloaded when the
//! user asks (`r`) — or by itself with the setting `watch_reload`.

use crate::app::App;
use crate::app::features::working_tree::WORKING_TREE_KEY;
use crate::app::models::Mode;
use crate::git;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

/// Seconds between readings when the settings say nothing.
const DEFAULT_WATCH_SECS: u64 = 2;
/// A reading may use at most a tenth of one core: the wait before the next
/// one is at least this many times as long as the reading took.
const SCAN_BACKOFF: u32 = 10;

/// What the watch remembers between two readings.
#[derive(Default)]
pub struct RepoWatchState {
    /// A reading in flight; `None` inside = it failed.
    rx: Option<Receiver<Option<git::RepoSnapshot>>>,
    /// Time between readings; `None` = watching is off (`watch_secs: 0`).
    interval: Option<Duration>,
    /// Earliest time of the next timed reading; `None` = now.
    next_due: Option<Instant>,
    /// `RepoSnapshot::stamp` of the reading the row 0 diff belongs to.
    stamp: u64,
    /// Branch of the previous reading, to tell a switch from a new commit.
    /// Outer `None` = no reading yet; inner `None` = detached HEAD.
    branch: Option<Option<String>>,
    /// HEAD is not the commit the list was loaded for. Stays on the status
    /// line until the list is reloaded or HEAD is back.
    pub notice: Option<String>,
    /// HEAD, branch and labels of the last reading seen while the Refs
    /// screen was open: when a reading differs, its lists are read again.
    refs_seen: Option<u64>,
    /// The same, with the working tree, of the last reading seen while
    /// the Undo view was open: when a reading differs, every entry is
    /// checked again.
    undo_seen: Option<(u64, u64, usize)>,
    /// `watch_reload`: a moved HEAD reloads the commit list instead of
    /// raising the notice.
    pub(crate) reload: bool,
    /// HEAD of the previous reading. A reload waits until two readings
    /// agree: a rebase or a script moves HEAD many times in a row.
    last_head: Option<Option<String>>,
    /// HEAD the watch last reloaded the list for. Never twice for the
    /// same one: a list that still differs after its reload gets the
    /// notice, not a reload every few seconds.
    reloaded_for: Option<Option<String>>,
}

/// One number for everything the Refs lists show that a reading knows:
/// HEAD, the branch, and where every branch and tag points.
fn refs_fingerprint(snapshot: &git::RepoSnapshot) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut labels: Vec<(&String, &str, u8, bool)> = snapshot
        .ref_labels
        .iter()
        .flat_map(|(hash, labels)| {
            labels
                .iter()
                .map(move |label| (hash, label.name.as_str(), label.kind as u8, label.is_head))
        })
        .collect();
    // The labels come out of a HashMap: sort, so the same refs always
    // give the same number.
    labels.sort_unstable();
    let mut hasher = DefaultHasher::new();
    (&snapshot.head, &snapshot.branch, labels).hash(&mut hasher);
    hasher.finish()
}

impl RepoWatchState {
    /// Forget a reading in flight; the next timed one starts as planned.
    pub(crate) fn discard_pending(&mut self) {
        self.rx = None;
    }

    /// `watch_secs` from the settings: missing = default, 0 = off, more
    /// than 60 counts as 60. `reload` = the setting `watch_reload`.
    pub(crate) fn new(watch_secs: Option<u64>, reload: bool) -> Self {
        let secs = watch_secs.unwrap_or(DEFAULT_WATCH_SECS);
        Self {
            reload,
            interval: (secs > 0).then(|| Duration::from_secs(secs.min(60))),
            ..Default::default()
        }
    }
}

impl RepoWatchState {
    /// `watch_secs` changed while running.
    pub(crate) fn set_interval(&mut self, watch_secs: Option<u64>) {
        let interval = Self::new(watch_secs, self.reload).interval;
        // A new interval starts now, not after the old wait.
        if interval != self.interval {
            self.interval = interval;
            self.next_due = None;
        }
    }
}

/// Wait before the next reading: the interval, longer after a slow reading.
fn next_wait(interval: Duration, took: Duration) -> Duration {
    interval.max(took.saturating_mul(SCAN_BACKOFF))
}

// ── App impl: reading, applying ────────────────

impl App {
    /// Read the repository again, off the UI thread. A newer call replaces
    /// a pending one, so a reading started before an in-app change never
    /// lands after it.
    pub(crate) fn refresh_working_tree(&mut self) {
        let repo_path = self.repo_path.clone();
        // The staging screen shows counters the commit list has no use for.
        let with_stats = self.staging.is_some();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let reading = match with_stats {
                true => git::repo_snapshot_with_stats(&repo_path),
                false => git::repo_snapshot(&repo_path),
            };
            let snapshot = reading
                .inspect_err(|e| tracing::debug!("repository reading failed: {e}"))
                .ok();
            let _ = tx.send(snapshot);
        });
        // Dropping the old receiver is what discards a reading in flight.
        self.repo_watch.rx = Some(rx);
    }

    /// Once per main loop turn: take a finished reading, start the next one
    /// when it is due. Costs one channel poll and one clock read when
    /// nothing happened.
    pub(crate) fn maybe_poll_repo(&mut self) {
        // The commit list, staging, the Refs screen and the Undo view
        // follow the repository. Not the others: squash and move hold row
        // indices, and nothing may change under a popup or the message
        // editor.
        // But a list that is not there yet has no row that could change:
        // staging just opened, a file in conflict open over it.
        let first_list = (self.staging.as_ref()).is_some_and(|staging| staging.refreshing && staging.files.is_empty());
        if !matches!(self.mode(), Mode::Normal | Mode::Staging | Mode::Refs | Mode::UndoList) && !first_list {
            return;
        }
        // One reading at a time: while one is out, no new one starts.
        if let Some(rx) = self.repo_watch.rx.take() {
            match rx.try_recv() {
                Ok(Some(snapshot)) => self.apply_repo_snapshot(snapshot),
                Ok(None) | Err(TryRecvError::Disconnected) => self.schedule_next_scan(None),
                Err(TryRecvError::Empty) => self.repo_watch.rx = Some(rx),
            }
            return;
        }
        let due = self
            .repo_watch
            .next_due
            .is_none_or(|due| Instant::now() >= due);
        // No timed reading while the history loads; `reload_history` starts
        // one itself.
        if self.repo_watch.interval.is_some() && due && !self.history_loading {
            self.refresh_working_tree();
        }
    }

    /// Set the time of the next timed reading. `took` = how long the last
    /// one ran (`None` after a failed one: the plain interval).
    fn schedule_next_scan(&mut self, took: Option<Duration>) {
        let interval = self.repo_watch.interval.unwrap_or_default();
        self.repo_watch.next_due =
            Some(Instant::now() + next_wait(interval, took.unwrap_or_default()));
    }

    /// Apply what differs from the screen, and nothing when nothing does.
    pub(crate) fn apply_repo_snapshot(&mut self, snapshot: git::RepoSnapshot) {
        let started = Instant::now();
        self.push_perf_metric("watch.scan", snapshot.took);
        self.schedule_next_scan(Some(snapshot.took));

        // The Refs screen follows branches and tags changed outside: its
        // lists are read again, the cursor stays on its ref.
        if self.refs.is_some() {
            let seen = refs_fingerprint(&snapshot);
            let before = self.repo_watch.refs_seen.replace(seen);
            if before.is_some_and(|before| before != seen) {
                self.reload_refs();
            }
        } else {
            self.repo_watch.refs_seen = None;
        }

        // The Undo view says for every entry whether it can be undone
        // now: that depends on HEAD, the refs and the working tree. Each
        // check asks git, so only when a reading differs. (A stash made
        // or dropped outside is not in a reading: `r` checks again.)
        if self.undo_view.is_some() {
            let seen = (refs_fingerprint(&snapshot), snapshot.stamp, snapshot.files.len());
            let before = self.repo_watch.undo_seen.replace(seen);
            if before.is_some_and(|before| before != seen) {
                self.refresh_undo_view();
            }
        } else {
            self.repo_watch.undo_seen = None;
        }

        // Working tree: the file list, and (by the stamp) the content of the files.
        let content_changed = snapshot.stamp != self.repo_watch.stamp;
        self.repo_watch.stamp = snapshot.stamp;
        if content_changed {
            // The row 0 patch is stale whichever screen is open.
            self.commit_diff_cache.remove(WORKING_TREE_KEY);
            self.commit_diff_file_cache.remove(WORKING_TREE_KEY);
        }
        self.working_tree.nested_repos = snapshot.nested_repos;
        let folders_changed = snapshot.untracked_folders != self.working_tree.untracked_folders;
        if folders_changed {
            self.working_tree.untracked_folders = snapshot.untracked_folders;
        }
        if self.staging.is_some() {
            // Row 0 of the commit list is read again on the way back.
            let repo_path = self.repo_path.clone();
            let mut files = snapshot.files;
            files.extend(self.working_tree.nested_repos.iter().cloned());
            if let Some(staging) = self.staging.as_mut() {
                staging.added_submodules = snapshot.added_submodules;
                let folders = self.working_tree.untracked_folders.clone();
                staging.apply_outside_change(&repo_path, files, folders, content_changed);
                staging.reading_landed(snapshot.stats);
            }
        } else if snapshot.files != self.working_tree.files || folders_changed {
            self.set_working_tree(snapshot.files);
        } else if content_changed && self.working_tree_selected() {
            // Same files, other content: the row and the scroll positions
            // stay where they are, only the patch loads again.
            self.schedule_selected_stats_load();
        }

        // HEAD and labels.
        let switched = self
            .repo_watch
            .branch
            .as_ref()
            .is_some_and(|before| *before != snapshot.branch);
        if snapshot.head != self.head_hash {
            let settled = !snapshot.busy
                && self.repo_watch.last_head.as_ref() == Some(&snapshot.head);
            let first_time = self.repo_watch.reloaded_for.as_ref() != Some(&snapshot.head);
            if self.repo_watch.reload && settled && first_time && self.list_idle() {
                self.repo_watch.reloaded_for = Some(snapshot.head.clone());
                self.reload_history("Repository changed outside ghh. Reloading history...".into());
            } else {
                // The list shows another history. Labels stay as loaded
                // too: list, HEAD mark and labels are one consistent
                // picture until the reload.
                self.repo_watch.notice = Some(match (&snapshot.branch, switched) {
                    (Some(branch), true) => {
                        format!("Switched to branch {branch} outside ghh. r: reload")
                    }
                    _ => "Repository changed outside ghh. r: reload".into(),
                });
            }
        } else {
            self.repo_watch.notice = None;
            if snapshot.ref_labels != self.ref_labels {
                self.ref_labels = snapshot.ref_labels;
                if let (Some(branch), true) = (&snapshot.branch, switched) {
                    self.status_message = Some(format!("Now on branch {branch}."));
                }
            }
        }
        self.repo_watch.branch = Some(snapshot.branch);
        self.repo_watch.last_head = Some(snapshot.head);
        self.push_perf_metric("watch.apply", started.elapsed());
    }

    /// The commit list is on screen with nothing over it and nothing
    /// running: `r` could be pressed, so the watch may reload too.
    fn list_idle(&self) -> bool {
        matches!(self.mode(), Mode::Normal)
            && !self.history_loading
            && self.context_menu.is_none()
            && self.diff_look.go.is_none()
            && !self.diff_find_typing()
            && !self.file_find_typing()
            && self.net_job.is_none()
            && self.staging_job.is_none()
            && self.file_search_job.is_none()
            && self.line_origin_job.is_none()
    }

    /// `r` in the commit list: load the history again, in the background.
    pub(crate) fn reload_repo(&mut self) {
        if self.full_history_required("reloading") {
            return;
        }
        self.reload_history("Reloading history...".into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::{FileStatus, StageState};
    use std::collections::HashMap;

    fn app(name: &str) -> App {
        let dir = std::env::temp_dir().join(format!("ghh-watch-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(dir.clone(), true);
        // Nothing is left behind in the temp folder: the app needs it
        // only to start.
        let _ = std::fs::remove_dir(&dir);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        app.head_hash = Some("head1".into());
        app
    }

    fn snapshot(files: Vec<FileStatus>, stamp: u64, head: &str, branch: &str) -> git::RepoSnapshot {
        git::RepoSnapshot {
            untracked_folders: Default::default(),
            files,
            nested_repos: Vec::new(),
            added_submodules: Vec::new(),
            stamp,
            head: Some(head.into()),
            branch: Some(branch.into()),
            busy: false,
            ref_labels: HashMap::new(),
            took: Duration::from_millis(1),
            stats: None,
        }
    }

    fn modified(path: &str) -> FileStatus {
        FileStatus {
            path: path.into(),
            stage_state: StageState::Unstaged,
            status_char: 'M',
        }
    }

    /// The Undo view open: a reading that differs from the one before
    /// checks every entry again, so a line says at once that it can no
    /// longer be undone; an equal reading asks git nothing.
    #[test]
    fn the_undo_view_checks_its_entries_again_when_a_reading_differs() {
        use crate::app::features::undo::UndoAction;
        use crate::git::refs::testing::{repo, run};
        let dir = repo("watch-undo");
        let hash = git::head_commit_hash(&dir).unwrap();
        run(&dir, &["branch", "watched"]);
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        app.head_hash = Some("head1".into());
        app.undo.record(&dir, UndoAction::BranchCreated { name: "watched".into(), hash });
        app.enter_undo_view();
        let blocked = |app: &App| app.undo_view.as_ref().unwrap().rows[0].blocked.clone();
        assert_eq!(blocked(&app), None);
        // The watch runs while this view is on screen.
        app.repo_watch.rx = None;
        app.repo_watch.next_due = None;
        app.maybe_poll_repo();
        assert!(app.repo_watch.rx.is_some(), "a reading was started");
        app.repo_watch.discard_pending();

        app.apply_repo_snapshot(snapshot(vec![], 1, "head1", "main"));
        run(&dir, &["branch", "-D", "watched"]);
        app.apply_repo_snapshot(snapshot(vec![], 1, "head1", "main"));
        assert_eq!(blocked(&app), None, "the same reading: not checked again");
        app.apply_repo_snapshot(snapshot(vec![], 2, "head1", "main"));
        assert_eq!(blocked(&app).as_deref(), Some("watched does not exist any more"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A reading equal to the one before keeps scroll, cached patch and
    /// status line as they are.
    #[test]
    fn unchanged_reading_touches_nothing() {
        let mut app = app("same");
        app.apply_repo_snapshot(snapshot(vec![modified("a")], 7, "head1", "main"));
        app.working_tree.details_scroll = 3;
        app.commit_diff_cache
            .insert(WORKING_TREE_KEY.into(), vec!["patch".into()]);
        app.status_message = None;

        app.apply_repo_snapshot(snapshot(vec![modified("a")], 7, "head1", "main"));
        assert_eq!(app.working_tree.details_scroll, 3, "scroll kept");
        assert!(app.commit_diff_cache.contains_key(WORKING_TREE_KEY));
        assert!(app.repo_watch.notice.is_none() && app.status_message.is_none());
    }

    #[test]
    fn content_change_drops_the_patch_and_keeps_the_scroll() {
        let mut app = app("content");
        app.apply_repo_snapshot(snapshot(vec![modified("a")], 7, "head1", "main"));
        app.working_tree.details_scroll = 3;
        app.commit_diff_cache
            .insert(WORKING_TREE_KEY.into(), vec!["patch".into()]);

        app.apply_repo_snapshot(snapshot(vec![modified("a")], 8, "head1", "main"));
        assert!(!app.commit_diff_cache.contains_key(WORKING_TREE_KEY));
        assert_eq!(app.working_tree.details_scroll, 3);
    }

    #[test]
    fn file_list_change_updates_row_0() {
        let mut app = app("files");
        app.apply_repo_snapshot(snapshot(vec![modified("a")], 1, "head1", "main"));
        assert!(app.working_tree_row_shown());
        app.apply_repo_snapshot(snapshot(
            vec![modified("a"), modified("b")],
            2,
            "head1",
            "main",
        ));
        assert_eq!(app.working_tree.files.len(), 2);
        app.apply_repo_snapshot(snapshot(Vec::new(), 3, "head1", "main"));
        assert!(!app.working_tree_row_shown(), "clean tree: no row");
    }

    #[test]
    fn moved_head_raises_a_notice_until_head_is_back() {
        let mut app = app("head");
        app.apply_repo_snapshot(snapshot(Vec::new(), 1, "head1", "main"));
        assert!(app.repo_watch.notice.is_none());

        app.apply_repo_snapshot(snapshot(Vec::new(), 1, "head2", "main"));
        let notice = app.repo_watch.notice.clone().unwrap();
        assert!(notice.contains("changed outside") && notice.contains("r: reload"));
        assert_eq!(app.head_hash.as_deref(), Some("head1"), "list untouched");

        app.apply_repo_snapshot(snapshot(Vec::new(), 1, "head3", "topic"));
        assert!(
            app.repo_watch
                .notice
                .as_deref()
                .unwrap()
                .contains("branch topic")
        );

        app.apply_repo_snapshot(snapshot(Vec::new(), 1, "head1", "main"));
        assert!(app.repo_watch.notice.is_none(), "HEAD back: notice gone");
    }

    /// `watch_reload`: the list loads again once two readings show the
    /// same new HEAD and nothing is under way; until then, and over a
    /// popup, the notice stands. One reload per HEAD.
    #[test]
    fn watch_reload_reloads_once_head_stands_still() {
        let mut app = app("reload");
        app.repo_watch.reload = true;
        app.apply_repo_snapshot(snapshot(Vec::new(), 1, "head1", "main"));

        app.apply_repo_snapshot(snapshot(Vec::new(), 1, "head2", "main"));
        assert!(app.repo_watch.notice.is_some(), "first sight: HEAD may move on");
        assert!(!app.history_loading);

        let mut rebasing = snapshot(Vec::new(), 1, "head2", "main");
        rebasing.busy = true;
        app.apply_repo_snapshot(rebasing);
        assert!(!app.history_loading, "not under a rebase");

        app.nav.push(Mode::Staging);
        app.apply_repo_snapshot(snapshot(Vec::new(), 1, "head2", "main"));
        assert!(!app.history_loading, "not behind another screen");
        app.nav.pop();

        app.apply_repo_snapshot(snapshot(Vec::new(), 1, "head2", "main"));
        assert!(app.history_loading && app.repo_watch.notice.is_none());

        // The reload did not get the list to this HEAD: say so, once is enough.
        app.history_loading = false;
        app.head_hash = Some("head1".into());
        app.apply_repo_snapshot(snapshot(Vec::new(), 1, "head2", "main"));
        assert!(!app.history_loading && app.repo_watch.notice.is_some());
    }

    /// Another branch on the same commit (switched to outside ghh): the
    /// labels are applied at once and no reload is asked for.
    #[test]
    fn labels_follow_when_head_did_not_move() {
        let mut app = app("labels");
        app.apply_repo_snapshot(snapshot(Vec::new(), 1, "head1", "main"));
        let mut moved = snapshot(Vec::new(), 1, "head1", "other");
        moved.ref_labels.insert(
            "head1".into(),
            vec![git::RefLabel {
                name: "other".into(),
                kind: git::RefKind::Branch,
                is_head: true,
            }],
        );
        app.apply_repo_snapshot(moved);
        assert_eq!(app.ref_labels["head1"][0].name, "other");
        assert!(app.repo_watch.notice.is_none());
        assert_eq!(app.status_message.as_deref(), Some("Now on branch other."));
    }

    /// The fingerprint changes with HEAD, the branch and the labels, and
    /// not with the files. (With the Refs screen open, a reading whose
    /// fingerprint differs from the one before reloads the lists; the
    /// first one only sets the baseline.)
    #[test]
    fn refs_fingerprint_follows_head_branch_and_labels() {
        let base = snapshot(Vec::new(), 1, "head1", "main");
        assert_eq!(refs_fingerprint(&base), refs_fingerprint(&base));
        let files_only = snapshot(vec![modified("a")], 9, "head1", "main");
        assert_eq!(
            refs_fingerprint(&base),
            refs_fingerprint(&files_only),
            "file changes are not ref changes"
        );
        assert_ne!(
            refs_fingerprint(&base),
            refs_fingerprint(&snapshot(Vec::new(), 1, "head2", "main"))
        );
        assert_ne!(
            refs_fingerprint(&base),
            refs_fingerprint(&snapshot(Vec::new(), 1, "head1", "other"))
        );
        let mut tagged = snapshot(Vec::new(), 1, "head1", "main");
        tagged.ref_labels.insert(
            "head1".into(),
            vec![git::RefLabel {
                name: "v1".into(),
                kind: git::RefKind::Tag,
                is_head: false,
            }],
        );
        assert_ne!(refs_fingerprint(&base), refs_fingerprint(&tagged));
    }

    /// The wait is ten times what the reading took, and never less than the
    /// interval.
    #[test]
    fn slow_reading_stretches_the_wait() {
        let two = Duration::from_secs(2);
        assert_eq!(next_wait(two, Duration::from_millis(5)), two);
        assert_eq!(
            next_wait(two, Duration::from_millis(500)),
            Duration::from_secs(5)
        );
    }

    #[test]
    fn watch_secs_zero_turns_watching_off() {
        assert!(RepoWatchState::new(Some(0), false).interval.is_none());
        assert_eq!(
            RepoWatchState::new(None, false).interval,
            Some(Duration::from_secs(DEFAULT_WATCH_SECS))
        );
        assert_eq!(
            RepoWatchState::new(Some(999), false).interval,
            Some(Duration::from_secs(60))
        );
    }
}

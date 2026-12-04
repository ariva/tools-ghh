//! Commit-list behaviour: selection movement, lazy per-commit stats/diff
//! loading, merge-branch collapsing, and graph-prefix computation.

use crate::app::App;
use crate::app::features::diff_preload::READ_AHEAD_REST;
use crate::app::models::{CommitListFocus, CommitListView, VisibleRow, parse_diff_files};
use crate::events::{ActionKind, AppEvent, EventTime};
use crate::git;
use crate::git::GraphEngine;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// How long the cursor must rest on a row before the UI thread reads
/// what the row shows: the uncommitted changes, and a commit when there
/// is no background reader. Holding an arrow key must not start a git
/// call for every row passed.
const SELECTED_STATS_DEBOUNCE: Duration = Duration::from_millis(400);

/// One drill-down level into a collapsed branch ("cd" into its hidden
/// commits). `saved_selected` + `saved_offset` restore the outer view on
/// Backspace exactly as it was — same cursor, same scroll position.
pub struct DrillFrame {
    /// The merge whose branch commits this level shows.
    pub merge_hash: String,
    /// How many commits the level holds (sub-merge branches included).
    pub count: usize,
    /// Selected row of the outer view when the drill started.
    pub saved_selected: Option<usize>,
    /// Scroll offset of the outer view when the drill started.
    pub saved_offset: usize,
    /// The search result of the outer view, put aside while this level
    /// is open and put back when it is left.
    pub outer_search: crate::app::features::search::SearchResult,
}

/// Row index of the collapsed-branch placeholder for `merge_hash`, if shown.
fn collapsed_row_position(visible: &[VisibleRow], merge_hash: &str) -> Option<usize> {
    visible.iter().position(
        |row| matches!(row, VisibleRow::CollapsedBranch { merge_hash: h, .. } if h == merge_hash),
    )
}

// ── App impl: selected commit, lazy details ────────────────

/// Where a commit stands in the merge view that is open
/// (`App::merge_point_in_view`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InView {
    /// A merge inside the view (its list position) brought it onto the
    /// line of the view.
    Merge(usize),
    /// It is on the line of the view: the merge of the view (its list
    /// position) brought it in.
    OnLine(usize),
    /// No view is open, or the commit is not one of its commits (the
    /// header row of the view, for one).
    NoView,
}

impl App {
    /// The commit under the cursor: a commit row or the header of a merge
    /// view. `None` on the working tree row and on a collapsed-branch
    /// placeholder. During a move preview it is the commit the row shows.
    pub fn selected_commit(&self) -> Option<&git::CommitInfo> {
        self.list_state
            .selected()
            .and_then(|i| match self.visible.get(i)? {
                VisibleRow::Commit { idx, .. } | VisibleRow::DrillHeader { idx, .. } => {
                    self.commits.get(self.display_idx(*idx))
                }
                VisibleRow::CollapsedBranch { .. } | VisibleRow::WorkingTree => None,
            })
    }

    /// Read what the panes show about the selected row and is not cached
    /// yet: change stats and author e-mail always; the whole message and the
    /// patch only while the diff pane is shown. Runs git synchronously, so
    /// cursor movement goes through `schedule_selected_stats_load` instead.
    /// Clears a pending scheduled load.
    pub fn load_selected_stats(&mut self) {
        if self.working_tree_selected() && self.show_commit_diff {
            self.load_working_tree_diff();
        }
        if let Some(commit) = self.selected_commit() {
            let hash = commit.hash.clone();
            let needs_email = commit.author_email.is_empty();
            let needs_full_message = self.show_commit_diff && commit.full_message.is_none();
            if !self.stats_cache.contains_key(&hash)
                && let Ok(stats) = git::get_commit_stats(&self.repo_path, &hash)
            {
                self.stats_cache.insert(hash.clone(), stats);
            }
            // The history walk does not carry e-mails; fill it in on the commit.
            if needs_email
                && let Some(commit_idx) = self.commit_position(&hash)
                && let Ok(author_email) = git::get_commit_author_email(&self.repo_path, &hash)
            {
                self.commits[commit_idx].author_email = author_email;
            }
            if needs_full_message
                && let Some(commit_idx) = self.commit_position(&hash)
                && let Ok(message) = git::get_commit_full_message(&self.repo_path, &hash)
            {
                self.commits[commit_idx].full_message = Some(message);
            }
            if self.show_commit_diff && !self.commit_diff_cache.contains_key(&hash) {
                let lines = match git::get_commit_diff(&self.repo_path, &hash) {
                    Ok(diff) => diff.lines().map(String::from).collect(),
                    Err(e) => vec![format!("Error loading diff: {e}")],
                };
                self.commit_diff_file_cache
                    .insert(hash.clone(), parse_diff_files(&lines));
                self.commit_diff_cache.insert(hash, lines);
            }
        }
        self.selected_stats_due_at = None;
        self.pick_searched_file();
    }

    /// The cursor is on another row, or what its row shows has changed.
    /// A commit is asked of the background reader at once, and the rows
    /// around it once the cursor has rested (`READ_AHEAD_REST`). What the
    /// UI thread reads itself waits for `SELECTED_STATS_DEBOUNCE`. Each
    /// call restarts the wait.
    pub fn schedule_selected_stats_load(&mut self) {
        let wait = match self.request_selected_details() {
            true => READ_AHEAD_REST,
            false => SELECTED_STATS_DEBOUNCE,
        };
        self.selected_stats_due_at = Some(Instant::now() + wait);
        self.pick_searched_file();
    }

    /// While a file search is active: narrow the patch of the selected
    /// commit to the first file the search matches, as a pick in the Files
    /// column does. Once for a row and a search, so "All files" stays picked.
    pub(crate) fn pick_searched_file(&mut self) {
        let patterns = &self.search.active_file_patterns;
        if patterns.is_empty() {
            return;
        }
        let Some(key) = self.selected_commit().map(|commit| commit.hash.clone()) else {
            return;
        };
        if (self.searched_file_picked.as_ref())
                .is_some_and(|(picked, by)| *picked == key && by == patterns)
        {
            return;
        }
        let Some(files) = self.commit_diff_file_cache.get(&key) else {
            return;
        };
        let found = git::first_matching_path(patterns, files.iter().map(|f| f.path.as_str()));
        self.searched_file_picked = Some((key, patterns.clone()));
        if let Some(index) = found {
            self.select_files_row(index + 1);
        }
    }

    /// Called on every pass of the event loop: the cursor has rested long
    /// enough. Does nothing before that.
    pub fn maybe_load_selected_stats(&mut self) {
        // Also a search that ends on the row the cursor is on gets its pick.
        self.pick_searched_file();
        if self
            .selected_stats_due_at
            .map(|due_at| Instant::now() >= due_at)
            .unwrap_or(false)
        {
            let started = Instant::now();
            // A commit the background reader has, or will have: nothing
            // is read here.
            match self.request_selected_details() {
                true => self.selected_stats_due_at = None,
                false => self.load_selected_stats(),
            }
            self.read_details_ahead();
            self.push_perf_metric("commit_list.deferred_stats_load", started.elapsed());
        }
    }

    // ── App impl: graph prefixes, list view ────────────────

    /// Drop everything computed from the commit list (graph prefixes,
    /// branch sets of merges, merge points). Call when `commits` changes.
    pub fn reset_graph_cache(&mut self) {
        // Commit list changed: both engines' caches (including the tree
        // engine's topology ranks) are invalid.
        self.classic_engine.reset_full();
        self.tree_engine.reset_full();
        self.prefix_writer = None;
        self.branch_commit_cache.clear();
        self.merge_points = None;
    }

    /// Engine used by the active view, if the view draws a graph at all.
    fn active_engine_kind(&self) -> Option<git::GraphEngineKind> {
        // Rows in date order with parents missing: lanes would be wrong
        // and change when the ordered list replaces them.
        if self.provisional_history {
            return None;
        }
        match self.commit_list_view {
            CommitListView::Simple => None,
            CommitListView::Graph => Some(git::GraphEngineKind::Classic),
            CommitListView::Focused => Some(git::GraphEngineKind::Tree),
        }
    }

    /// `l`: next list view (Simple / Graph / Focused, in the order of
    /// `CommitListView::next`).
    pub(crate) fn cycle_commit_list_view(&mut self) {
        self.commit_list_view = self.commit_list_view.next();
    }

    /// `L`: the previous list view.
    pub(crate) fn cycle_commit_list_view_back(&mut self) {
        self.commit_list_view = self.commit_list_view.prev();
    }

    /// Compute the graph prefixes the active view needs for the rows up to
    /// `end`, before they are drawn. The plain list extends the engine
    /// toward `end`, at most one batch (`GRAPH_PREFIX_BATCH`) per call; a
    /// masked list (collapse, drill, filter) computes all its rows once
    /// per mask and stores them as row overrides. Does nothing in the
    /// Simple view.
    pub fn ensure_graph_prefixes_for_visible_range(&mut self, _start: usize, end: usize) {
        const GRAPH_PREFIX_BATCH: usize = 20_000; // pure in-memory since parents ship with the walk
        let started = Instant::now();
        if self.visible.is_empty() {
            return;
        }
        let Some(kind) = self.active_engine_kind() else {
            return; // Simple view draws no graph
        };
        // The tree engine needs the full parent topology for its rank table.
        if kind == git::GraphEngineKind::Tree {
            let len = self.commits.len();
            if let Err(e) = git::populate_commit_parents(&self.repo_path, &mut self.commits, 0, len)
            {
                self.status_message = Some(format!("Error loading commit parents: {e}"));
                return;
            }
        }
        // Both engines write the same per-commit prefix fields; when the
        // active view switches engines, the incoming engine must recompute.
        if self.prefix_writer != Some(kind) {
            self.classic_engine.reset();
            self.tree_engine.reset();
            self.prefix_writer = Some(kind);
            self.masked_prefixes_ready = false;
        }
        // Masked view (collapse, drill or search filter): rows are a subset of
        // the commits, so prefixes come from the hidden-aware windowed walk.
        // `rebuild_visible` clears the mask on the plain fast path.
        if !self.collapsed_hidden_flags.is_empty() {
            // The hidden-aware walk starts at commit 0 regardless of the
            // requested window, so it costs O(total commits). Run it ONCE per
            // mask change over every visible row (rows keep their overrides);
            // subsequent draws skip it entirely.
            if self.masked_prefixes_ready {
                return;
            }
            let mut commit_ord = 0usize;
            for row in self.visible.iter() {
                match row {
                    // DrillHeader is part of the engine's visible walk (its
                    // commit is unhidden), so it counts like a commit row.
                    VisibleRow::Commit { .. } | VisibleRow::DrillHeader { .. } => {
                        commit_ord += 1;
                    }
                    VisibleRow::CollapsedBranch { .. } | VisibleRow::WorkingTree => {}
                }
            }
            if commit_ord == 0 {
                return;
            }
            let (visible_start, visible_end) = (0, commit_ord);
            let mut prefixes: HashMap<usize, (String, Vec<u8>)> = HashMap::new();
            {
                let engine: &mut dyn git::GraphEngine = match kind {
                    git::GraphEngineKind::Classic => &mut self.classic_engine,
                    git::GraphEngineKind::Tree => &mut self.tree_engine,
                };
                engine.prefixes_in_window(
                    &self.commits,
                    &self.collapsed_hidden_flags,
                    visible_start,
                    visible_end,
                    &mut |idx, prefix, prefix_lanes| {
                        prefixes.insert(idx, (prefix, prefix_lanes));
                    },
                );
            }
            for row in self.visible.iter_mut() {
                if let VisibleRow::Commit {
                    idx,
                    prefix_override,
                    ..
                }
                | VisibleRow::DrillHeader {
                    idx,
                    prefix_override,
                } = row
                    && let Some(computed) = prefixes.remove(idx)
                {
                    *prefix_override = Some(computed);
                }
            }
            self.masked_prefixes_ready = true;
            self.push_perf_metric("commit_list.ensure_graph_prefixes", started.elapsed());
            return;
        }
        // Plain list: the engine extends incrementally and writes the prefixes
        // into the commits themselves.
        let commit_end = end.min(self.commits.len());
        let engine: &mut dyn git::GraphEngine = match kind {
            git::GraphEngineKind::Classic => &mut self.classic_engine,
            git::GraphEngineKind::Tree => &mut self.tree_engine,
        };
        // Already computed that far: nothing to do.
        let old_end = engine.computed_until();
        if commit_end <= old_end {
            return;
        }
        let compute_end = (old_end + GRAPH_PREFIX_BATCH).min(commit_end);
        // The classic engine only needs parents for the batch it processes.
        if kind == git::GraphEngineKind::Classic
            && let Err(e) = git::populate_commit_parents(
                &self.repo_path,
                &mut self.commits,
                old_end,
                compute_end,
            )
        {
            self.status_message = Some(format!("Error loading commit parents: {e}"));
            return;
        }
        let engine: &mut dyn git::GraphEngine = match kind {
            git::GraphEngineKind::Classic => &mut self.classic_engine,
            git::GraphEngineKind::Tree => &mut self.tree_engine,
        };
        engine.extend(&mut self.commits, compute_end);
        self.push_perf_metric("commit_list.ensure_graph_prefixes", started.elapsed());
    }

    // ── App impl: diff pane, Files column ────────────────

    /// Show or hide the diff pane. Either way the focus returns to the
    /// list and the pane's scroll starts at the top; showing it reads the
    /// selected row's diff is asked for right away.
    pub(crate) fn toggle_commit_diff(&mut self) {
        self.show_commit_diff = !self.show_commit_diff;
        self.commit_diff_scroll = 0;
        self.commit_diff_info_scroll = 0;
        self.commit_list_focus = CommitListFocus::List;
        if self.show_commit_diff {
            // The uncommitted changes, or no background reader: read here.
            if !self.request_selected_details() {
                self.load_selected_stats();
            }
        } else {
            self.clear_text_selection();
        }
    }

    /// Files of the selected row's diff, in patch order. Empty while the
    /// diff is not loaded.
    fn selected_diff_files(&self) -> &[crate::app::CommitDiffFile] {
        self.selected_diff_key()
            .and_then(|key| self.commit_diff_file_cache.get(key))
            .map_or(&[], Vec::as_slice)
    }

    /// The one file the patch pane is narrowed to, if any. A pick made for
    /// another commit does not count.
    pub(crate) fn diff_file_only(&self) -> Option<usize> {
        let (key, index) = self.diff_file_only.as_ref()?;
        let files = self.selected_diff_files();
        (self.selected_diff_key() == Some(key.as_str()) && files.len() > 1 && *index < files.len())
            .then_some(*index)
    }

    /// Which lines of the selected diff the patch pane shows: all of them,
    /// or the part of the one file picked. `None` while the diff loads.
    pub(crate) fn shown_diff_range(&self) -> Option<std::ops::Range<usize>> {
        let lines = self.commit_diff_cache.get(self.selected_diff_key()?)?;
        Some(super::diff_files::file_range(
            lines,
            self.selected_diff_files(),
            self.diff_file_only(),
        ))
    }

    /// The lines of `shown_diff_range`. `None` while the diff loads.
    pub(crate) fn shown_diff_lines(&self) -> Option<&[String]> {
        let range = self.shown_diff_range()?;
        Some(&self.commit_diff_cache.get(self.selected_diff_key()?)?[range])
    }

    /// With all files shown: the file the patch pane is scrolled into.
    pub(crate) fn scrolled_into_diff_file(&self) -> Option<usize> {
        if self.diff_file_only().is_some() {
            return None;
        }
        // A diff folded to the matches of its search: the line of the
        // whole text the pane is at.
        let line = self.diff_look.find.origin_line(self.commit_diff_scroll);
        super::diff_files::file_scrolled_into(self.selected_diff_files(), line)
    }

    /// Rows of the Files column: "All files" first when there is more than
    /// one file, then the files.
    pub(crate) fn files_rows(&self) -> usize {
        super::diff_files::files_rows(self.selected_diff_files().len())
    }

    /// The row of the Files column that is picked.
    pub(crate) fn files_row(&self) -> usize {
        self.diff_file_only().map_or(0, |index| index + 1)
    }

    /// Pick a row of the Files column: a file narrows the patch pane to its
    /// changes; "All files" shows everything again, at the file left.
    pub(crate) fn select_files_row(&mut self, row: usize) {
        let files = self.selected_diff_files();
        if files.len() < 2 || row > files.len() {
            return;
        }
        let was = self.diff_file_only();
        if row == 0 {
            // Back to all files: scroll to the file that was shown alone.
            self.commit_diff_scroll = was.map_or(self.commit_diff_scroll, |i| files[i].diff_line);
            self.diff_file_only = None;
        } else if was != Some(row - 1) {
            self.diff_file_only = self
                .selected_diff_key()
                .map(|key| (key.to_string(), row - 1));
            self.commit_diff_scroll = 0;
        }
        self.clear_text_selection();
    }

    /// Path of the file picked in the Files column, if one is.
    pub(crate) fn picked_diff_path(&self) -> Option<&str> {
        let file = self.selected_diff_files().get(self.diff_file_only()?)?;
        Some(file.path.as_str())
    }

    /// Pick the file with this path in the Files column. A diff without
    /// it keeps what it shows.
    pub(crate) fn select_files_path(&mut self, path: &str) {
        let index = (self.selected_diff_files().iter()).position(|file| file.path == path);
        if let Some(index) = index {
            self.select_files_row(index + 1);
        }
    }

    /// Move the pick in the Files column, stopping at its first and last row.
    pub(crate) fn move_files_row(&mut self, delta: isize) {
        let last = self.files_rows().saturating_sub(1);
        self.select_files_row(self.files_row().saturating_add_signed(delta).min(last));
    }

    /// Tab / Shift+Tab: move the focus to the next (or previous) pane that
    /// exists right now, wrapping around.
    pub(crate) fn cycle_commit_diff_focus(&mut self, forward: bool) {
        // Panes that exist right now, in Tab order.
        let mut panes = vec![CommitListFocus::List];
        if self.show_commit_diff {
            panes.extend([
                CommitListFocus::DiffInfo,
                CommitListFocus::Files,
                CommitListFocus::Diff,
            ]);
        }
        if self.working_tree_selected() {
            panes.push(CommitListFocus::Details);
        }
        let at = panes
            .iter()
            .position(|pane| *pane == self.commit_list_focus)
            .unwrap_or(0);
        // Going back is a step of len - 1: no negative numbers with usize.
        let step = if forward { 1 } else { panes.len() - 1 };
        self.commit_list_focus = panes[(at + step) % panes.len()];
    }

    // ── App impl: cursor movement, jumps ────────────────

    /// Select the visible row that corresponds to `commit_idx` in `self.commits`.
    /// Only commit rows count: the header of a merge view is not selected,
    /// and a commit that is not in the view leaves the selection as it is.
    pub(crate) fn select_commit_idx(&mut self, commit_idx: usize) {
        if let Some(vis_idx) = self
            .visible
            .iter()
            .position(|row| matches!(row, VisibleRow::Commit { idx, .. } if *idx == commit_idx))
        {
            self.list_state.select(Some(vis_idx));
        }
    }

    /// One row down; stays on the last row. With nothing selected yet it
    /// selects the first row.
    pub(crate) fn move_down(&mut self) {
        let len = self.visible.len();
        if len == 0 {
            return;
        }
        let next = match self.list_state.selected() {
            Some(i) if i + 1 < len => i + 1,
            Some(i) => i,
            None => 0,
        };
        self.list_state.select(Some(next));
    }

    pub(crate) fn move_up(&mut self) {
        let prev = match self.list_state.selected() {
            Some(0) | None => 0,
            Some(i) => i - 1,
        };
        self.list_state.select(Some(prev));
    }

    pub(crate) fn move_top(&mut self) {
        if !self.visible.is_empty() {
            self.list_state.select(Some(0));
        }
    }

    /// Jump to the previous/next visible commit that carries a branch or tag
    /// label ({ and } keys, gitk has nothing like it).
    pub(crate) fn jump_labeled(&mut self, forward: bool) {
        let Some(current) = self.list_state.selected() else {
            return;
        };
        let rows = self.visible.len();
        // Going up from row 0 wraps to usize::MAX, which ends the loop below.
        let step = |i: usize| if forward { i + 1 } else { i.wrapping_sub(1) };
        let mut i = step(current);
        while i < rows {
            if let Some(VisibleRow::Commit { idx, .. }) = self.visible.get(i)
                && self.ref_labels.contains_key(&self.commits[*idx].hash)
            {
                self.list_state.select(Some(i));
                self.schedule_selected_stats_load();
                return;
            }
            i = step(i);
        }
        self.status_message = Some(format!(
            "No labeled commit {}.",
            if forward { "below" } else { "above" }
        ));
    }

    /// Jump to the selected commit's first parent ([) or nearest child (]).
    pub(crate) fn jump_parent_or_child(&mut self, to_parent: bool) {
        let Some(commit_idx) = self.selected_commit_index() else {
            return;
        };
        let target = if to_parent {
            self.commits
                .get(commit_idx)
                .and_then(|c| c.parent_indices.as_ref())
                .and_then(|p| p.first().copied())
        } else {
            // Topological order puts children above their parent; the nearest
            // one scanning upward is the "first" child.
            (0..commit_idx).rev().find(|&i| {
                self.commits[i]
                    .parent_indices
                    .as_ref()
                    .is_some_and(|p| p.contains(&commit_idx))
            })
        };
        match target {
            Some(idx) => {
                self.select_commit_idx(idx);
                self.schedule_selected_stats_load();
            }
            None => {
                self.status_message = Some(
                    if to_parent {
                        "No parent (root commit)."
                    } else {
                        "No child in view."
                    }
                    .into(),
                );
            }
        }
    }

    /// Mainline commit that merged `commit_idx` in, or None when the commit
    /// sits on the mainline itself. Lazy one-pass compute, cached until the
    /// commit list changes; gated on full history (partial topology would
    /// mis-stamp commits near the load boundary).
    pub(crate) fn merge_point_of(&mut self, commit_idx: usize) -> Option<usize> {
        if self.history_loading {
            return None;
        }
        if self.merge_points.is_none() {
            let head_idx = self
                .head_hash
                .as_deref()
                .and_then(|hash| self.commit_position(hash))
                .unwrap_or(0);
            self.merge_points = Some(git::compute_merge_points(&self.commits, head_idx));
        }
        let stamp = self.merge_points.as_ref()?.get(commit_idx).copied()?;
        (stamp != u32::MAX).then_some(stamp as usize)
    }

    /// In a merge view, where `commit_idx` stands in it: on the view's own
    /// line, or brought onto that line by a merge inside the view — the
    /// next level down, which `\` opens and `m` jumps to.
    ///
    /// The line of a view is the first-parent chain of the branch its
    /// merge brought in (from each parent but the first), as far as it
    /// stays in the view. As for the mainline (`compute_merge_points`):
    /// from each commit of that chain, oldest first, the ancestors not
    /// claimed yet are that commit's. Only the commits of the view are
    /// walked, so the size of the history does not matter.
    pub(crate) fn merge_point_in_view(&mut self, commit_idx: usize) -> InView {
        let Some(view_hash) = self.drill_stack.last().map(|frame| frame.merge_hash.clone()) else {
            return InView::NoView;
        };
        let Some(view_merge) = self.commit_position(&view_hash) else {
            return InView::NoView;
        };
        let scope: HashSet<usize> = self.drill_scope_depths(&view_hash).into_keys().collect();
        if !scope.contains(&commit_idx) {
            return InView::NoView;
        }
        let parents_of = |idx: usize| self.commits[idx].parent_indices.as_deref().unwrap_or(&[]);
        let mut claimed: HashSet<usize> = HashSet::new();
        for &tip in parents_of(view_merge).iter().skip(1) {
            // The line of the branch, newest first.
            let mut line = Vec::new();
            let mut cursor = Some(tip);
            while let Some(idx) = cursor.filter(|idx| scope.contains(idx) && claimed.insert(*idx)) {
                line.push(idx);
                cursor = parents_of(idx).first().copied();
            }
            if line.contains(&commit_idx) {
                return InView::OnLine(view_merge);
            }
            for &on_line in line.iter().rev() {
                let mut stack: Vec<usize> = parents_of(on_line).to_vec();
                while let Some(idx) = stack.pop() {
                    if !scope.contains(&idx) || !claimed.insert(idx) {
                        continue;
                    }
                    if idx == commit_idx {
                        return InView::Merge(on_line);
                    }
                    stack.extend(parents_of(idx));
                }
            }
        }
        InView::NoView
    }

    /// Row currently showing `commit_idx`, DrillHeader included.
    fn visible_row_of(&self, commit_idx: usize) -> Option<usize> {
        self.visible.iter().position(|row| {
            matches!(row,
                VisibleRow::Commit { idx, .. } | VisibleRow::DrillHeader { idx, .. }
                    if *idx == commit_idx)
        })
    }

    /// Select the row showing `commit_idx`, leaving whatever scope hides it:
    /// drill views are exited, an active filter is dropped, collapsed
    /// branches containing it are expanded. Returns a note describing the
    /// scope that was left, or None when the commit was already in view;
    /// Err(()) when it cannot be shown at all.
    pub(crate) fn reveal_and_select_commit(
        &mut self,
        commit_idx: usize,
    ) -> Result<Option<&'static str>, ()> {
        if let Some(row) = self.visible_row_of(commit_idx) {
            self.list_state.select(Some(row));
            return Ok(None);
        }
        if !self.drill_stack.is_empty() {
            // All merge views are left at once: the result of the list
            // they were entered from is the one the outermost kept.
            let outermost = std::mem::take(&mut self.drill_stack).into_iter().next();
            if let Some(frame) = outermost {
                self.search_leaves_view(frame.outer_search);
            }
            self.rebuild_visible();
            if let Some(row) = self.visible_row_of(commit_idx) {
                self.list_state.select(Some(row));
                return Ok(Some("left drill view"));
            }
        }
        if self.search.filter_active {
            self.search.filter_active = false;
            self.rebuild_visible();
            if let Some(row) = self.visible_row_of(commit_idx) {
                self.list_state.select(Some(row));
                return Ok(Some("filter removed"));
            }
        }
        if !self.collapsed_merges.is_empty() {
            let hiding: Vec<String> = self
                .collapsed_merges
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .into_iter()
                .filter(|hash| self.branch_indices_for(hash).contains(&commit_idx))
                .collect();
            if !hiding.is_empty() {
                for hash in hiding {
                    self.collapsed_merges.remove(&hash);
                }
                self.rebuild_visible();
                if let Some(row) = self.visible_row_of(commit_idx) {
                    self.list_state.select(Some(row));
                    return Ok(Some("branch expanded"));
                }
            }
        }
        Err(())
    }

    /// Jump to the mainline merge that brought the selected commit in (m).
    /// Works from any view: leaves drill/filter/collapse scopes when the
    /// merge lives outside them. Remembers where it came from for
    /// `jump_back_from_merge_point`.
    pub(crate) fn jump_to_merge_point(&mut self) {
        if self.full_history_required("finding the merge point") {
            return;
        }
        let Some(commit_idx) = self.selected_commit_index() else {
            return;
        };
        // Inside a merge view the answer is looked for in the view first:
        // the merge that brought the commit onto the line of the view, or
        // the merge of the view itself (its header row).
        let in_view = match self.merge_point_in_view(commit_idx) {
            InView::Merge(merge_idx) => Some((merge_idx, "inside this view")),
            InView::OnLine(view_merge) => Some((view_merge, "the merge of this view")),
            InView::NoView => None,
        };
        if let Some((merge_idx, what)) = in_view
            && let Some(row) = self.visible_row_of(merge_idx)
        {
            self.list_state.select(Some(row));
            self.merge_jump_origin = Some(self.commits[commit_idx].hash.clone());
            self.schedule_selected_stats_load();
            let c = &self.commits[merge_idx];
            self.status_message =
                Some(format!("Merged via {} {} ({what}). M: back", c.short_hash(), c.message));
            return;
        }
        match self.merge_point_of(commit_idx) {
            Some(merge_idx) => match self.reveal_and_select_commit(merge_idx) {
                Ok(note) => {
                    self.merge_jump_origin = Some(self.commits[commit_idx].hash.clone());
                    self.schedule_selected_stats_load();
                    let c = &self.commits[merge_idx];
                    let suffix = note.map(|n| format!(" ({n})")).unwrap_or_default();
                    self.status_message = Some(format!(
                        "Merged via {} {}{suffix}. M: back",
                        c.short_hash(),
                        c.message
                    ));
                }
                Err(()) => {
                    let c = &self.commits[merge_idx];
                    self.status_message = Some(format!(
                        "Merged via {} {} — not in current view.",
                        c.short_hash(),
                        c.message
                    ));
                }
            },
            None => {
                self.status_message =
                    Some("On the mainline — committed directly (no PR merge).".into());
            }
        }
    }

    /// Return to the commit the last `m` jump started from (`M`). One step
    /// back, not a history: the origin is forgotten once used. Scopes that
    /// `m` left (drill, filter) stay left; the commit is selected in the
    /// view as it is now.
    pub(crate) fn jump_back_from_merge_point(&mut self) {
        let Some(hash) = self.merge_jump_origin.take() else {
            self.status_message = Some("Nothing to return to: m jumps to a merge first.".into());
            return;
        };
        let Some(commit_idx) = self.commit_position(&hash) else {
            self.status_message = Some("The commit m jumped from is no longer in the list.".into());
            return;
        };
        match self.reveal_and_select_commit(commit_idx) {
            Ok(note) => {
                self.schedule_selected_stats_load();
                let c = &self.commits[commit_idx];
                let suffix = note.map(|n| format!(" ({n})")).unwrap_or_default();
                self.status_message =
                    Some(format!("Back to {} {}{suffix}", c.short_hash(), c.message));
            }
            Err(()) => {
                self.status_message =
                    Some("The commit m jumped from is not in the current view.".into());
            }
        }
    }

    /// A/M/D/R for the active file search on this commit, lazily computed
    /// against the first parent and cached by hash.
    pub(crate) fn search_file_status(&mut self, commit_idx: usize) -> Option<char> {
        if self.search.active_file_patterns.is_empty() {
            return None;
        }
        let hash = self.commits.get(commit_idx)?.hash.clone();
        if let Some(cached) = self.file_status_cache.get(&hash) {
            return *cached;
        }
        let status =
            git::file_status_in_commit(&self.repo_path, &hash, &self.search.active_file_patterns)
                .ok()
                .flatten();
        self.file_status_cache.insert(hash, status);
        status
    }

    /// Commit index (into `commits`) of the selected row, if it is a commit.
    pub(crate) fn selected_commit_index(&self) -> Option<usize> {
        self.list_state
            .selected()
            .and_then(|i| match self.visible.get(i)? {
                VisibleRow::Commit { idx, .. } | VisibleRow::DrillHeader { idx, .. } => Some(*idx),
                VisibleRow::CollapsedBranch { .. } | VisibleRow::WorkingTree => None,
            })
    }

    /// Jump halfway toward the end (or start) of the list — repeated presses
    /// binary-search through the history.
    pub(crate) fn move_halfway(&mut self, toward_end: bool) {
        let len = self.visible.len();
        if len == 0 {
            return;
        }
        let current = self.list_state.selected().unwrap_or(0);
        let target = if toward_end {
            current + (len - 1 - current) / 2
        } else {
            current / 2
        };
        self.list_state.select(Some(target));
    }

    pub(crate) fn move_bottom(&mut self) {
        let len = self.visible.len();
        if len > 0 {
            self.list_state.select(Some(len - 1));
        }
    }

    /// A page down, stopping at the last row. A page of 0 rows still moves one.
    pub(crate) fn move_page_down(&mut self, page_size: usize) {
        let len = self.visible.len();
        if len == 0 {
            return;
        }
        let next = match self.list_state.selected() {
            Some(i) => (i + page_size.max(1)).min(len - 1),
            None => 0,
        };
        self.list_state.select(Some(next));
    }

    /// A page up, stopping at the first row. A page of 0 rows still moves one.
    pub(crate) fn move_page_up(&mut self, page_size: usize) {
        if self.visible.is_empty() {
            return;
        }
        let prev = match self.list_state.selected() {
            Some(i) => i.saturating_sub(page_size.max(1)),
            None => 0,
        };
        self.list_state.select(Some(prev));
    }

    // ── App impl: visible rows, collapse, merge views ────────────────

    /// Rebuild `visible` from the commits and everything that hides rows:
    /// collapsed merges, the innermost merge view (drill) and the search
    /// filter. Call after any of them changes. Keeps the selected row index
    /// (clamped to the new length); callers that want a certain commit
    /// selected select it afterwards.
    pub(crate) fn rebuild_visible(&mut self) {
        let rebuild_started = Instant::now();
        self.masked_prefixes_ready = false;
        let commit_len = self.commits.len();
        let parents_started = Instant::now();
        if let Err(e) =
            git::populate_commit_parents(&self.repo_path, &mut self.commits, 0, commit_len)
        {
            self.status_message = Some(format!("Error loading commit parents: {e}"));
            return;
        }
        self.push_perf_metric(
            "commit_list.rebuild_visible.populate_parents",
            parents_started.elapsed(),
        );

        // Gather the inputs the pure row builder needs (cached lookups need
        // &mut self, so this stays here).
        // Hidden mask: every commit of a collapsed merge's branch, and per
        // merge how many it hides (for the placeholder row).
        let collapsed: Vec<String> = self.collapsed_merges.iter().cloned().collect();
        // Hidden commits of the drilled-into merge become the whole view; the
        // drilled merges themselves must not hide their branches here.
        let scope_hash = self.drill_stack.last().map(|f| f.merge_hash.clone());
        let scope_depths: Option<HashMap<usize, usize>> = scope_hash
            .clone()
            .map(|hash| self.drill_scope_depths(&hash));
        let hidden_started = Instant::now();
        let mut hidden_flags = vec![false; self.commits.len()];
        let mut merge_hidden_counts: HashMap<usize, usize> = HashMap::new();
        for merge_hash in collapsed {
            // A merge that is drilled into shows its branch: its collapse
            // does not apply while its view is open.
            if self.drill_stack.iter().any(|f| f.merge_hash == merge_hash) {
                continue;
            }
            let branch = self.branch_indices_for(&merge_hash);
            if let Some(merge_idx) = self.commit_position(&merge_hash) {
                merge_hidden_counts.insert(merge_idx, branch.len());
            }
            for idx in branch {
                if let Some(flag) = hidden_flags.get_mut(idx) {
                    *flag = true;
                }
            }
        }
        self.push_perf_metric(
            "commit_list.rebuild_visible.build_hidden_set",
            hidden_started.elapsed(),
        );

        let prefix_started = Instant::now();
        let spec = VisibleSpec {
            hidden_flags,
            merge_hidden_counts,
            header_idx: scope_hash.as_ref().and_then(|h| self.commit_position(h)),
            scope_depths,
            filter_matches: self.filter_applies().then(|| self.search.matches.clone()),
            no_overrides: self.collapsed_merges.is_empty(),
        };
        let (visible, final_hidden) = build_visible_rows(&self.commits, spec);
        self.collapsed_hidden_flags = final_hidden;
        self.visible = visible;
        self.ensure_working_tree_row();
        self.push_perf_metric(
            "commit_list.rebuild_visible.compute_visible_prefixes",
            prefix_started.elapsed(),
        );

        // Keep the cursor on a row that exists.
        let new_len = self.visible.len();
        if new_len == 0 {
            self.list_state.select(None);
        } else if let Some(sel) = self.list_state.selected() {
            self.list_state.select(Some(sel.min(new_len - 1)));
        }
        self.push_perf_metric(
            "commit_list.rebuild_visible.total",
            rebuild_started.elapsed(),
        );
    }

    /// Indices of the commits a merge brought in (its side branch — see
    /// `git::find_branch_commit_indices`). Cached per merge hash; empty
    /// when the hash is not in the list.
    pub(crate) fn branch_indices_for(&mut self, merge_hash: &str) -> Vec<usize> {
        if let Some(cached) = self.branch_commit_cache.get(merge_hash) {
            return cached.clone();
        }
        let Some(merge_idx) = self.commit_position(merge_hash) else {
            return vec![];
        };
        let branch = git::find_branch_commit_indices(&self.commits, merge_idx);
        self.branch_commit_cache
            .insert(merge_hash.to_string(), branch.clone());
        branch
    }

    /// Drill scope: the merge's branch commits plus, transitively, the branch
    /// commits of every merge inside it. A sub-merge's branch can be excluded
    /// from the plain "unique to branch" set (e.g. a topic also merged to
    /// mainline separately), yet its commits still belong under this header.
    /// Returns commit index → nesting depth (direct branch = 1, sub-merge
    /// branches deeper). BFS keeps the shallowest depth when a commit is
    /// reachable through several merges.
    pub(crate) fn drill_scope_depths(&mut self, merge_hash: &str) -> HashMap<usize, usize> {
        // ponytail: caps keep "merge master into branch" sub-merges from
        // nesting half the repo inside one drill (found on a 455k-commit
        // repo, where the uncapped closure spun for minutes). A skipped
        // sub-merge still renders as ▼ and can be drilled directly.
        const SUB_MERGE_EXPANSION_CAP: usize = 100;
        const DRILL_SCOPE_CAP: usize = 5_000;
        let mut depths: HashMap<usize, usize> = HashMap::new();
        let mut queue: std::collections::VecDeque<(String, usize)> =
            std::collections::VecDeque::from([(merge_hash.to_string(), 0)]);
        let mut seen_merges: HashSet<String> = HashSet::new();
        while let Some((hash, depth)) = queue.pop_front() {
            if !seen_merges.insert(hash.clone()) {
                continue;
            }
            if depths.len() >= DRILL_SCOPE_CAP {
                break;
            }
            let branch = self.branch_indices_for(&hash);
            // Too big to nest: see the caps above.
            if depth > 0 && branch.len() > SUB_MERGE_EXPANSION_CAP {
                continue;
            }
            for idx in branch {
                if let std::collections::hash_map::Entry::Vacant(entry) = depths.entry(idx) {
                    entry.insert(depth + 1);
                    if self.commits[idx].is_merge {
                        queue.push_back((self.commits[idx].hash.clone(), depth + 1));
                    }
                }
            }
        }
        depths
    }

    /// Space: collapse the branch of the selected merge into one
    /// placeholder row, or expand it again. Works on a merge commit, on its
    /// placeholder and on the header of a merge view.
    pub(crate) fn toggle_collapse(&mut self) {
        let started = Instant::now();
        let selected_row = self.list_state.selected().and_then(|i| self.visible.get(i));
        let from_placeholder = matches!(selected_row, Some(VisibleRow::CollapsedBranch { .. }));
        let hash = match selected_row {
            Some(VisibleRow::Commit { idx, .. }) => {
                let c = &self.commits[*idx];
                if !c.is_merge {
                    self.status_message = Some("Not a merge commit.".into());
                    return;
                }
                c.hash.clone()
            }
            Some(VisibleRow::CollapsedBranch { merge_hash, .. }) => merge_hash.clone(),
            Some(VisibleRow::DrillHeader { idx, .. }) => self.commits[*idx].hash.clone(),
            Some(VisibleRow::WorkingTree) | None => return,
        };
        if self.collapsed_merges.remove(&hash) {
            self.status_message = Some("Branch expanded.".into());
            self.event_bus.emit(AppEvent::Action {
                kind: ActionKind::BranchExpanded { hash: hash.clone() },
                screen: self.current_screen(),
                at: EventTime::now(),
            });
            self.rebuild_visible();
            // When expanding from the placeholder row, jump to the merge commit.
            if from_placeholder && let Some(commit_idx) = self.commit_position(&hash) {
                self.select_commit_idx(commit_idx);
            }
        } else {
            let count = self.branch_indices_for(&hash).len();
            if count == 0 {
                self.status_message = Some("No collapsible branch found.".into());
                return;
            }
            self.collapsed_merges.insert(hash.clone());
            self.status_message = Some(format!(
                "Collapsed {count} commit{}. Space to expand.",
                if count == 1 { "" } else { "s" }
            ));
            self.event_bus.emit(AppEvent::Action {
                kind: ActionKind::BranchCollapsed { hash },
                screen: self.current_screen(),
                at: EventTime::now(),
            });
            self.rebuild_visible();
        }
        self.push_perf_metric("commit_list.toggle_collapse", started.elapsed());
    }

    /// Enter the branch commits of the selected row, like `cd`-ing into a
    /// folder. Works on a collapsed-branch placeholder or any merge commit.
    pub(crate) fn drill_into_selected(&mut self) {
        // Which merge to enter.
        let merge_hash = match self.list_state.selected().and_then(|i| self.visible.get(i)) {
            Some(VisibleRow::CollapsedBranch { merge_hash, .. }) => merge_hash.clone(),
            Some(VisibleRow::Commit { idx, .. }) => {
                let c = &self.commits[*idx];
                if !c.is_merge {
                    return;
                }
                c.hash.clone()
            }
            _ => return,
        };
        let count = self.drill_scope_depths(&merge_hash).len();
        if count == 0 {
            self.status_message = Some("No collapsible branch found.".into());
            return;
        }
        self.breadcrumb_start = None;
        self.drill_stack.push(DrillFrame {
            merge_hash: merge_hash.clone(),
            count,
            saved_selected: self.list_state.selected(),
            saved_offset: self.list_state.offset(),
            outer_search: Default::default(),
        });
        self.search_enters_view();
        self.rebuild_visible();
        // A view with the header alone (every branch commit hidden) is no
        // view: undo the drill.
        if !self
            .visible
            .iter()
            .any(|row| matches!(row, VisibleRow::Commit { .. }))
        {
            self.undo_empty_drill();
            return;
        }
        self.list_state.select(Some(0));
        self.schedule_selected_stats_load();
        let short = &merge_hash[..merge_hash.len().min(8)];
        self.status_message = Some(format!(
            "Showing {count} commit{} of {short}. Esc / Backspace: back.",
            if count == 1 { "" } else { "s" }
        ));
    }

    /// The merge view just entered has no commit to show: leave it. The
    /// list is as it was, cursor and scroll too — the rebuild for the
    /// empty view moved them to its only row.
    fn undo_empty_drill(&mut self) {
        if let Some(frame) = self.drill_stack.pop() {
            self.search_leaves_view(frame.outer_search);
            self.rebuild_visible();
            let last = self.visible.len().saturating_sub(1);
            self.list_state.select(frame.saved_selected.map(|row| row.min(last)));
            *self.list_state.offset_mut() = frame.saved_offset.min(last);
        }
        self.status_message = Some("No commits in this branch.".into());
    }

    /// `\` (also Shift+Enter): show the "PR" that brought the selected commit in —
    /// drill into its nearest mainline merge (merge pinned on top as the
    /// header row, branch commits below) with the ORIGINAL commit
    /// pre-selected. Backspace restores the outer view exactly.
    pub(crate) fn drill_into_merge_of_selected(&mut self) {
        if self.full_history_required("finding the merge point") {
            return;
        }
        let Some(commit_idx) = self.selected_commit_index() else {
            return;
        };
        // Inside a merge view: one level down, to the merge that brought
        // the commit onto the line of the view. A commit on that line
        // itself was brought in by the merge of the view, which is open.
        let merge_idx = match self.merge_point_in_view(commit_idx) {
            InView::Merge(merge_idx) => Some(merge_idx),
            InView::OnLine(view_merge) => {
                let hash = &self.commits[view_merge].hash;
                let short = &hash[..hash.len().min(8)];
                self.status_message = Some(format!(
                    "Already showing the merge of this commit ({short}). Backspace: back."
                ));
                return;
            }
            InView::NoView => self.merge_point_of(commit_idx),
        };
        let Some(merge_idx) = merge_idx else {
            self.status_message = Some("Commit is on the mainline — no containing merge.".into());
            return;
        };
        let merge_hash = self.commits[merge_idx].hash.clone();
        // That merge is already open, at this level or an outer one: go to
        // it instead of stacking a second copy of the same screen.
        if let Some(depth) = self
            .drill_stack
            .iter()
            .position(|frame| frame.merge_hash == merge_hash)
        {
            let was_current = depth + 1 == self.drill_stack.len();
            self.drill_back_to(depth + 1);
            if let Some(row) = self.visible_row_of(commit_idx) {
                self.list_state.select(Some(row));
            }
            self.schedule_selected_stats_load();
            let short = &merge_hash[..merge_hash.len().min(8)];
            self.status_message = Some(if was_current {
                format!("Already showing the merge of this commit ({short}). Backspace: back.")
            } else {
                format!("Back at the merge of this commit ({short}). Backspace: back.")
            });
            return;
        }
        let count = self.drill_scope_depths(&merge_hash).len();
        if count == 0 {
            self.status_message = Some("No branch commits under the containing merge.".into());
            return;
        }
        self.breadcrumb_start = None;
        self.drill_stack.push(DrillFrame {
            merge_hash: merge_hash.clone(),
            count,
            saved_selected: self.list_state.selected(),
            saved_offset: self.list_state.offset(),
            outer_search: Default::default(),
        });
        self.search_enters_view();
        self.rebuild_visible();
        // A view with the header alone (every branch commit hidden) is no
        // view: undo the drill.
        if !self
            .visible
            .iter()
            .any(|row| matches!(row, VisibleRow::Commit { .. }))
        {
            self.undo_empty_drill();
            return;
        }
        // Land on the commit the user came from (falls back to the top when
        // it sits under a collapsed sub-merge inside the drill view).
        let row = self.visible_row_of(commit_idx);
        self.list_state.select(row.or(Some(0)));
        self.schedule_selected_stats_load();
        let short = &merge_hash[..merge_hash.len().min(8)];
        self.status_message = Some(format!(
            "Merged via {short}: {count} commit{}. Esc / Backspace: back.",
            if count == 1 { "" } else { "s" }
        ));
    }

    /// Back to a given drill depth (0 = outer list) by unwinding one level
    /// at a time, so every level's saved cursor/scroll restores properly.
    pub(crate) fn drill_back_to(&mut self, target_depth: usize) {
        while self.drill_stack.len() > target_depth {
            self.drill_back();
        }
    }

    /// Leave the current drill level and restore the outer view's cursor.
    pub(crate) fn drill_back(&mut self) {
        self.breadcrumb_start = None;
        let Some(frame) = self.drill_stack.pop() else {
            return;
        };
        self.search_leaves_view(frame.outer_search);
        self.rebuild_visible();
        // Prefer the placeholder of the merge just left (rows may have
        // shifted meanwhile); otherwise the row that was selected then.
        let target = collapsed_row_position(&self.visible, &frame.merge_hash)
            .or(frame.saved_selected)
            .map(|i| i.min(self.visible.len().saturating_sub(1)));
        if self.visible.is_empty() {
            self.list_state.select(None);
        } else {
            self.list_state.select(target.or(Some(0)));
            // Restore the scroll position too: with the same offset and the
            // same selection the outer view renders exactly as it did at
            // drill time (the viewport only moves when the selection would
            // fall outside it).
            *self.list_state.offset_mut() =
                frame.saved_offset.min(self.visible.len().saturating_sub(1));
        }
        self.schedule_selected_stats_load();
        let short = &frame.merge_hash[..frame.merge_hash.len().min(8)];
        self.status_message = Some(format!("Back from branch of {short}."));
    }
}

// ── Visible rows: pure builder ────────────────

/// Inputs of the pure visible-row builder, gathered by rebuild_visible
/// (cached lookups need &mut App; assembling rows does not).
pub(crate) struct VisibleSpec {
    /// Rows hidden by collapsed branches (index-aligned with commits).
    pub hidden_flags: Vec<bool>,
    /// merge idx -> hidden branch size, for the "N commits hidden" marker.
    pub merge_hidden_counts: HashMap<usize, usize>,
    /// The drilled-into merge (pinned on top as a read-only header).
    pub header_idx: Option<usize>,
    /// Drill scope: commit idx -> nesting depth. None = not drilled.
    pub scope_depths: Option<HashMap<usize, usize>>,
    /// Sorted match indices while the search filter is on. None = off.
    pub filter_matches: Option<Vec<usize>>,
    /// Fast path allowed: no collapsed merges at all.
    pub no_overrides: bool,
}

/// Pure: assemble the visible rows and the final hidden mask (the mask the
/// graph engines honor for collapse/drill/filter).
pub(crate) fn build_visible_rows(
    commits: &[crate::git::CommitInfo],
    spec: VisibleSpec,
) -> (Vec<VisibleRow>, Vec<bool>) {
    let VisibleSpec {
        mut hidden_flags,
        merge_hidden_counts,
        header_idx,
        scope_depths,
        filter_matches,
        no_overrides,
    } = spec;
    let filter_on = filter_matches.is_some();

    // Search filter: non-matching commits become hidden, same mask the
    // graph engines already honor. The drill header stays visible — it is
    // the view's context, not a list entry.
    if let Some(matches) = &filter_matches {
        for (i, flag) in hidden_flags.iter_mut().enumerate() {
            if Some(i) != header_idx && matches.binary_search(&i).is_err() {
                *flag = true;
            }
        }
    }

    let mut visible: Vec<VisibleRow> = Vec::new();
    if no_overrides && scope_depths.is_none() && !filter_on {
        // Fast path: everything visible, no mask to keep.
        visible.extend((0..commits.len()).map(|i| VisibleRow::Commit {
            idx: i,
            prefix_override: None,
            depth: 0,
        }));
        return (visible, Vec::new());
    }

    // Drill view: pin the drilled-into merge on top as a read-only group
    // header (DrillHeader rows can't be drilled again).
    if let Some(merge_idx) = header_idx {
        visible.push(VisibleRow::DrillHeader {
            idx: merge_idx,
            prefix_override: None,
        });
    }
    let indices: Vec<usize> = match &scope_depths {
        Some(depths) => {
            // Everything outside the drill scope is hidden, so the graph
            // engines mask lanes the same way collapse does. The header
            // merge stays visible so the tree connects it to its rows.
            let mut scope_indices: Vec<usize> = depths.keys().copied().collect();
            scope_indices.sort_unstable();
            let mut in_scope = vec![false; commits.len()];
            for &i in &scope_indices {
                if let Some(flag) = in_scope.get_mut(i) {
                    *flag = true;
                }
            }
            if let Some(merge_idx) = header_idx
                && let Some(flag) = in_scope.get_mut(merge_idx)
            {
                *flag = true;
            }
            for (i, flag) in hidden_flags.iter_mut().enumerate() {
                if !in_scope[i] {
                    *flag = true;
                }
            }
            scope_indices
        }
        None => (0..commits.len()).collect(),
    };
    for i in indices {
        if hidden_flags.get(i).copied().unwrap_or(false) {
            continue;
        }
        visible.push(VisibleRow::Commit {
            idx: i,
            prefix_override: None,
            depth: scope_depths
                .as_ref()
                .and_then(|depths| depths.get(&i).copied())
                .unwrap_or(0),
        });
        if let Some(&count) = merge_hidden_counts.get(&i) {
            visible.push(VisibleRow::CollapsedBranch {
                count,
                merge_hash: commits[i].hash.clone(),
            });
        }
    }
    (visible, hidden_flags)
}

#[cfg(test)]
mod tests {
    use super::collapsed_row_position;
    use crate::app::models::VisibleRow;

    #[test]
    fn finds_placeholder_row_by_merge_hash() {
        let visible = vec![
            VisibleRow::Commit {
                idx: 0,
                prefix_override: None,
                depth: 0,
            },
            VisibleRow::CollapsedBranch {
                count: 3,
                merge_hash: "abc".into(),
            },
            VisibleRow::Commit {
                idx: 4,
                prefix_override: None,
                depth: 0,
            },
        ];
        assert_eq!(collapsed_row_position(&visible, "abc"), Some(1));
        assert_eq!(collapsed_row_position(&visible, "zzz"), None);
    }
}

#[cfg(test)]
mod visible_rows_tests {
    use super::{VisibleSpec, build_visible_rows};
    use crate::app::models::VisibleRow;
    use std::collections::HashMap;

    fn commits(n: usize) -> Vec<crate::git::CommitInfo> {
        (0..n)
            .map(|i| crate::git::CommitInfo {
                hash: format!("hash{i}"),
                message: String::new(),
                full_message: None,
                author_name: String::new(),
                author_email: String::new(),
                timestamp: 0,
                offset_minutes: 0,
                parent_indices: Some(vec![]),
                is_merge: false,
                graph_prefix: String::new(),
                graph_prefix_lanes: Vec::new(),
            })
            .collect()
    }

    fn spec(n: usize) -> VisibleSpec {
        VisibleSpec {
            hidden_flags: vec![false; n],
            merge_hidden_counts: HashMap::new(),
            header_idx: None,
            scope_depths: None,
            filter_matches: None,
            no_overrides: true,
        }
    }

    fn commit_indices(rows: &[VisibleRow]) -> Vec<usize> {
        rows.iter()
            .filter_map(|r| match r {
                VisibleRow::Commit { idx, .. } => Some(*idx),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn fast_path_lists_everything_in_order() {
        let (rows, mask) = build_visible_rows(&commits(5), spec(5));
        assert_eq!(commit_indices(&rows), vec![0, 1, 2, 3, 4]);
        assert!(mask.is_empty(), "fast path keeps no mask");
    }

    #[test]
    fn collapsed_branch_hides_rows_and_places_marker() {
        let cs = commits(5);
        let mut sp = spec(5);
        sp.no_overrides = false;
        // Merge at 1 hides 2 and 3.
        sp.hidden_flags[2] = true;
        sp.hidden_flags[3] = true;
        sp.merge_hidden_counts.insert(1, 2);
        let (rows, mask) = build_visible_rows(&cs, sp);
        assert_eq!(commit_indices(&rows), vec![0, 1, 4]);
        let marker = rows
            .iter()
            .find_map(|r| match r {
                VisibleRow::CollapsedBranch { count, merge_hash } => {
                    Some((*count, merge_hash.clone()))
                }
                _ => None,
            })
            .expect("marker row");
        assert_eq!(marker, (2, "hash1".into()));
        // Marker sits directly after its merge row.
        let pos = rows
            .iter()
            .position(|r| matches!(r, VisibleRow::Commit { idx: 1, .. }))
            .unwrap();
        assert!(matches!(rows[pos + 1], VisibleRow::CollapsedBranch { .. }));
        assert_eq!(mask, vec![false, false, true, true, false]);
    }

    #[test]
    fn drill_scope_pins_header_and_applies_depths() {
        let cs = commits(6);
        let mut sp = spec(6);
        sp.no_overrides = false;
        sp.header_idx = Some(1);
        sp.scope_depths = Some([(2usize, 0usize), (3, 1)].into());
        let (rows, mask) = build_visible_rows(&cs, sp);
        assert!(matches!(rows[0], VisibleRow::DrillHeader { idx: 1, .. }));
        assert_eq!(commit_indices(&rows), vec![2, 3]);
        let depths: Vec<usize> = rows
            .iter()
            .filter_map(|r| match r {
                VisibleRow::Commit { depth, .. } => Some(*depth),
                _ => None,
            })
            .collect();
        assert_eq!(depths, vec![0, 1]);
        // Everything outside the scope is masked for the graph engines —
        // EXCEPT the header merge, which stays unmasked so the tree
        // connects it to its branch rows.
        assert_eq!(mask, vec![true, false, false, false, true, true]);
    }

    #[test]
    fn filter_keeps_matches_and_header_only() {
        let cs = commits(5);
        let mut sp = spec(5);
        sp.no_overrides = false;
        sp.filter_matches = Some(vec![1, 3]);
        let (rows, _) = build_visible_rows(&cs, sp);
        assert_eq!(commit_indices(&rows), vec![1, 3]);
        // Drilled + filtered: the header survives even when unmatched
        // (headers always come with a scope in practice).
        let mut sp = spec(5);
        sp.no_overrides = false;
        sp.header_idx = Some(0);
        sp.scope_depths = Some([(3usize, 0usize), (4, 0)].into());
        sp.filter_matches = Some(vec![3]);
        let (rows, _) = build_visible_rows(&cs, sp);
        assert!(matches!(rows[0], VisibleRow::DrillHeader { idx: 0, .. }));
        assert_eq!(
            commit_indices(&rows),
            vec![3],
            "4 filtered out, header kept"
        );
    }

    /// Invariant: no commit index appears twice, whatever the spec.
    #[test]
    fn no_duplicate_rows_across_specs() {
        let cs = commits(8);
        for (hidden, header, matches) in [
            (vec![1, 2], Some(0), None),
            (vec![], None, Some(vec![0, 4, 7])),
            (vec![3], Some(2), Some(vec![2, 3, 5])),
        ] {
            let mut sp = spec(8);
            sp.no_overrides = false;
            for i in hidden {
                sp.hidden_flags[i] = true;
            }
            sp.header_idx = header;
            sp.filter_matches = matches;
            let (rows, _) = build_visible_rows(&cs, sp);
            let mut seen = std::collections::HashSet::new();
            for idx in commit_indices(&rows) {
                assert!(seen.insert(idx), "commit {idx} listed twice");
            }
        }
    }
}

#[cfg(test)]
mod repo_tests {
    use crate::app::App;
    use crate::app::models::VisibleRow;
    use crate::git;
    use crate::git::refs::testing::{repo, run};
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    /// main: root, "main two" and, on top, the merge of `topic` ("topic
    /// one" adds t.txt, "topic two" changes it).
    fn merged_repo(name: &str) -> PathBuf {
        let dir = repo(name);
        run(&dir, &["merge", "-q", "--no-ff", "-m", "merge topic", "topic"]);
        dir
    }

    fn open(dir: &Path) -> App {
        let mut app = App::new(dir.to_path_buf(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        // The tests open the diff pane (shown by default) themselves.
        app.show_commit_diff = false;
        let commits = git::load_commits(dir, app.commit_sort).unwrap();
        app.replace_commits(commits);
        app.status_message = None;
        app
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    fn select(app: &mut App, subject: &str) -> String {
        let idx = app
            .commits
            .iter()
            .position(|commit| commit.message == subject)
            .unwrap_or_else(|| panic!("no commit {subject:?}"));
        app.select_commit_idx(idx);
        app.commits[idx].hash.clone()
    }

    fn subjects(app: &App) -> Vec<String> {
        app.visible
            .iter()
            .map(|row| match row {
                VisibleRow::Commit { idx, .. } => app.commits[*idx].message.clone(),
                VisibleRow::DrillHeader { idx, .. } => format!("[{}]", app.commits[*idx].message),
                VisibleRow::CollapsedBranch { count, .. } => format!("+{count}"),
                VisibleRow::WorkingTree => "W".into(),
            })
            .collect()
    }

    /// The list shows a commit at once; what is behind it (numbers, e-mail)
    /// is read when it is selected, once.
    #[test]
    fn details_of_the_selected_commit_are_read_and_kept() {
        let dir = merged_repo("list-details");
        let mut app = open(&dir);
        let hash = select(&mut app, "topic two");
        assert!(app.stats_cache.is_empty());
        app.schedule_selected_stats_load();
        app.load_selected_stats();
        let stats = app.stats_cache.get(&hash).expect("numbers of the commit");
        assert_eq!(
            (stats.files_added, stats.files_modified, stats.files_deleted),
            (0, 1, 0)
        );
        assert_eq!((stats.lines_inserted, stats.lines_deleted), (1, 1));
        assert_eq!(app.selected_commit().unwrap().author_email, "t@t");
        assert_eq!(app.selected_stats_due_at, None, "nothing left to read");
        // Without the diff pane the diff is not read.
        assert!(app.commit_diff_cache.is_empty());

        let added = select(&mut app, "topic one");
        app.load_selected_stats();
        assert_eq!(app.stats_cache[&added].files_added, 1);
        assert_eq!(app.stats_cache.len(), 2, "the first one is kept");
        cleanup(&dir);
    }

    /// With the diff pane shown the patch and the whole message are read
    /// too, and the files of the patch are listed.
    #[test]
    fn diff_of_the_selected_commit_is_read_when_the_diff_pane_is_shown() {
        let dir = merged_repo("list-diff");
        let mut app = open(&dir);
        let hash = select(&mut app, "topic two");
        app.toggle_commit_diff();
        assert!(app.show_commit_diff);
        assert!(!app.commit_diff_cache.contains_key(&hash), "not read by the key press");
        app.settle_details();
        let lines = app.commit_diff_cache.get(&hash).expect("the patch");
        assert!(lines.iter().any(|line| line == "diff --git a/t.txt b/t.txt"));
        assert!(lines.iter().any(|line| line == "+topic two"));
        assert!(lines.iter().any(|line| line == "-topic one"));
        let files = &app.commit_diff_file_cache[&hash];
        assert_eq!(files.len(), 1);
        assert_eq!(
            (files[0].path.as_str(), files[0].status, files[0].additions, files[0].deletions),
            ("t.txt", 'M', 1, 1)
        );
        assert_eq!(
            app.selected_commit().unwrap().full_message.as_deref().map(str::trim),
            Some("topic two")
        );
        assert_eq!(app.shown_diff_lines().map(<[String]>::len), Some(lines.len()));
        assert_eq!(app.files_rows(), 1, "one file: no All files row");
        cleanup(&dir);
    }

    /// A commit is asked of the background reader the moment the cursor
    /// is on it. Nothing about it is read by the key press or by the turn
    /// of the loop: it is there when the reader has answered. Pane open
    /// or closed, all of it is read.
    #[test]
    fn details_of_the_selected_commit_come_from_the_background_reader() {
        let dir = merged_repo("list-background");
        let mut app = open(&dir);
        let hash = select(&mut app, "topic two");
        assert!(!app.show_commit_diff);
        app.schedule_selected_stats_load();
        assert!(app.stats_cache.is_empty() && app.commit_diff_cache.is_empty());
        app.selected_stats_due_at = Some(Instant::now());
        app.maybe_load_selected_stats();
        assert_eq!(app.selected_stats_due_at, None);
        assert!(app.stats_cache.is_empty(), "the UI thread read nothing");

        app.settle_details();
        assert_eq!(app.stats_cache[&hash].lines_inserted, 1);
        assert!(app.commit_diff_cache[&hash].iter().any(|line| line == "+topic two"));
        assert_eq!(app.commit_diff_file_cache[&hash].len(), 1);
        let commit = app.selected_commit().unwrap();
        assert_eq!(commit.author_email, "t@t");
        assert_eq!(commit.full_message.as_deref().map(str::trim), Some("topic two"));
        cleanup(&dir);
    }

    /// Without a background reader the numbers are read on the UI thread
    /// a moment after the cursor stops, not on every row it passes.
    #[test]
    fn details_are_read_only_when_their_time_has_come() {
        let dir = merged_repo("list-debounce");
        let mut app = open(&dir);
        app.preload.stop();
        select(&mut app, "topic two");
        app.selected_stats_due_at = None;
        app.maybe_load_selected_stats();
        assert!(app.stats_cache.is_empty(), "nothing was asked for");

        app.schedule_selected_stats_load();
        assert!(app.selected_stats_due_at.unwrap() > Instant::now());
        app.selected_stats_due_at = Some(Instant::now() + Duration::from_secs(3600));
        app.maybe_load_selected_stats();
        assert!(app.stats_cache.is_empty(), "not yet");

        app.selected_stats_due_at = Some(Instant::now());
        app.maybe_load_selected_stats();
        assert_eq!(app.stats_cache.len(), 1);
        assert_eq!(app.selected_stats_due_at, None);
        cleanup(&dir);
    }

    /// A merge made by git: its branch is found, collapsed, opened as a
    /// merge view, and `m` finds it from a commit it brought in.
    #[test]
    fn merge_of_a_repository_collapses_drills_and_is_jumped_to() {
        let dir = merged_repo("list-merge");
        let mut app = open(&dir);
        assert_eq!(
            subjects(&app),
            ["merge topic", "topic two", "topic one", "main two", "root"]
        );
        assert!(app.commits[0].is_merge);
        let merge = select(&mut app, "merge topic");
        let short = &merge[..8];

        app.toggle_collapse();
        assert_eq!(subjects(&app), ["merge topic", "+2", "main two", "root"]);
        app.toggle_collapse();
        assert_eq!(app.visible.len(), 5);

        app.drill_into_selected();
        assert_eq!(subjects(&app), ["[merge topic]", "topic two", "topic one"]);
        assert_eq!(
            app.status_message.as_deref(),
            Some(format!("Showing 2 commits of {short}. Esc / Backspace: back.").as_str())
        );
        app.drill_back();
        assert_eq!(app.selected_commit().unwrap().message, "merge topic");

        select(&mut app, "topic one");
        app.jump_to_merge_point();
        assert_eq!(app.selected_commit().unwrap().message, "merge topic");
        select(&mut app, "main two");
        app.jump_to_merge_point();
        assert_eq!(app.selected_commit().unwrap().message, "main two");
        assert_eq!(
            app.status_message.as_deref(),
            Some("On the mainline — committed directly (no PR merge).")
        );
        cleanup(&dir);
    }

    /// A file search picks the file it found in the Files column of the
    /// commit the cursor is on, once: "All files" picked by hand stays
    /// until the cursor has been on another commit.
    #[test]
    fn a_file_search_picks_the_found_file_in_the_files_column() {
        let dir = merged_repo("list-file-pick");
        let mut app = open(&dir);
        let patch: Vec<String> = [
            "diff --git a/a.rs b/a.rs",
            "+one",
            "diff --git a/src/b.rs b/src/b.rs",
            "+two",
            "diff --git a/c.rs b/c.rs",
            "+three",
        ]
        .map(String::from)
        .into();
        for subject in ["topic one", "topic two"] {
            let hash = select(&mut app, subject);
            app.commit_diff_file_cache
                .insert(hash.clone(), crate::app::models::parse_diff_files(&patch));
            app.commit_diff_cache.insert(hash, patch.clone());
        }
        app.pick_searched_file();
        assert_eq!(app.diff_file_only(), None, "no file search active");

        // The search ends on the row the cursor is on, its diff is read:
        // the next pass of the event loop makes the pick.
        app.search.active_file_patterns = vec!["B.rs".into()];
        app.maybe_load_selected_stats();
        assert_eq!(app.diff_file_only(), Some(1));
        assert_eq!(app.shown_diff_lines().unwrap(), &patch[2..4]);

        app.select_files_row(0);
        app.pick_searched_file();
        assert_eq!(app.diff_file_only(), None, "all files, picked by hand, stay");

        select(&mut app, "topic one");
        app.schedule_selected_stats_load();
        assert_eq!(app.diff_file_only(), Some(1), "picked again on another commit");

        app.search.active_file_patterns = vec!["nothing.rs".into()];
        app.pick_searched_file();
        assert_eq!(app.diff_file_only(), Some(1), "no match: the pick is left alone");
        cleanup(&dir);
    }

    /// The letter in front of a row matched by a file search: what the
    /// commit did to the file. Read once per commit.
    #[test]
    fn file_search_letter_says_what_the_commit_did_to_the_file() {
        let dir = merged_repo("list-file-letter");
        let mut app = open(&dir);
        let at = |app: &App, subject: &str| {
            app.commits
                .iter()
                .position(|commit| commit.message == subject)
                .unwrap()
        };
        let (added, changed, other) = (
            at(&app, "topic one"),
            at(&app, "topic two"),
            at(&app, "main two"),
        );
        assert_eq!(app.search_file_status(added), None, "no file search active");
        assert!(app.file_status_cache.is_empty());

        app.search.active_file_patterns = vec!["t.txt".into()];
        assert_eq!(app.search_file_status(added), Some('A'));
        assert_eq!(app.search_file_status(changed), Some('M'));
        assert_eq!(app.search_file_status(other), None);
        assert_eq!(app.file_status_cache.len(), 3, "also the miss is kept");
        assert_eq!(app.search_file_status(usize::MAX), None, "no such commit");
        cleanup(&dir);
    }
}

#[cfg(test)]
mod feature_tests {
    use super::testing::{app_with, commit, dirty_files, linear, merge_chain};
    use crate::app::App;
    use crate::app::models::{CommitListFocus, VisibleRow};
    use crate::git::CommitInfo;

    /// A pull request that has merges of its own, as on linux:
    ///   0 head -> [1]
    ///   1 PR   -> [9, 2]   the merge on the mainline
    ///   2 A1   -> [5, 3]   tip of the branch, itself a merge (brings 3, 4)
    ///   3      -> [4]
    ///   4      -> [8]
    ///   5 A2   -> [8, 6]   a merge on the line of the branch (brings 6, 7)
    ///   6      -> [7]
    ///   7      -> [8]
    ///   8      -> [9]      the first commit of the branch
    ///   9      -> [10]     mainline
    ///   10     -> []
    fn pull_request_with_merges() -> Vec<CommitInfo> {
        [vec![1], vec![9, 2], vec![5, 3], vec![4], vec![8], vec![8, 6], vec![7], vec![8], vec![9], vec![10], vec![]]
            .into_iter()
            .enumerate()
            .map(|(i, parents)| commit(i, parents))
            .collect()
    }

    /// Inside a merge view `\` goes one level down: to the merge inside
    /// the view that brought the commit onto the view's line — not to the
    /// merge on the mainline, which is the view that is open already.
    #[test]
    fn backslash_inside_a_merge_view_opens_the_merge_one_level_down() {
        use super::InView;
        let mut app = app_with(pull_request_with_merges(), "feat-in-view");
        let views = |app: &App| -> Vec<String> {
            app.drill_stack.iter().map(|frame| frame.merge_hash.clone()).collect()
        };
        // From the whole list: the merge on the mainline, as ever.
        app.select_commit_idx(6);
        assert_eq!(app.merge_point_in_view(6), InView::NoView);
        app.drill_into_merge_of_selected();
        assert_eq!(views(&app), ["hash1"]);
        assert_eq!(app.selected_commit_index(), Some(6), "the cursor stays on the commit");

        // In that view: where each commit stands.
        assert_eq!(app.merge_point_in_view(6), InView::Merge(5));
        assert_eq!(app.merge_point_in_view(7), InView::Merge(5));
        assert_eq!(app.merge_point_in_view(3), InView::Merge(2));
        for on_line in [2, 5, 8] {
            assert_eq!(app.merge_point_in_view(on_line), InView::OnLine(1), "{on_line}");
        }
        assert_eq!(app.merge_point_in_view(1), InView::NoView, "the header row");
        assert_eq!(app.merge_point_in_view(9), InView::NoView, "not in the view");

        // `\` again: one level down, into the merge that brought it in.
        app.drill_into_merge_of_selected();
        assert_eq!(views(&app), ["hash1", "hash5"]);
        assert_eq!(app.selected_commit_index(), Some(6));
        assert!(app.status_message.as_deref().unwrap().starts_with("Merged via hash5"), "{:?}", app.status_message);
        // There the commit is on the view's own line: nothing below.
        assert_eq!(app.merge_point_in_view(6), InView::OnLine(5));
        app.drill_into_merge_of_selected();
        assert_eq!(views(&app), ["hash1", "hash5"], "no third level, and the view stays");
        assert_eq!(
            app.status_message.as_deref(),
            Some("Already showing the merge of this commit (hash5). Backspace: back.")
        );
        // Backspace goes up one level at a time, the cursor on the commit.
        app.drill_back();
        assert_eq!(views(&app), ["hash1"]);
        assert_eq!(app.selected_commit_index(), Some(6));
        app.drill_back();
        assert!(app.drill_stack.is_empty());

        // A commit on the line of the first view: that view's merge
        // brought it in, and it is open.
        app.select_commit_idx(8);
        app.drill_into_merge_of_selected();
        assert_eq!(views(&app), ["hash1"]);
        app.drill_into_merge_of_selected();
        assert_eq!(views(&app), ["hash1"]);
        assert_eq!(
            app.status_message.as_deref(),
            Some("Already showing the merge of this commit (hash1). Backspace: back.")
        );
    }

    /// `m` inside a merge view jumps to the merge inside the view (or, for
    /// a commit on the view's line, to the header of the view) and stays
    /// in the view; `M` goes back.
    #[test]
    fn m_inside_a_merge_view_jumps_to_the_merge_in_the_view() {
        let mut app = app_with(pull_request_with_merges(), "feat-in-view-m");
        app.select_commit_idx(6);
        app.drill_into_merge_of_selected();
        app.jump_to_merge_point();
        assert_eq!(app.drill_stack.len(), 1, "the view stays");
        assert_eq!(app.selected_commit_index(), Some(5));
        assert_eq!(
            app.status_message.as_deref(),
            Some("Merged via hash5 subject-5 (inside this view). M: back")
        );
        app.jump_back_from_merge_point();
        assert_eq!((app.selected_commit_index(), app.drill_stack.len()), (Some(6), 1));
        // On the line of the view: the header, which is the merge of the view.
        app.select_commit_idx(5);
        app.jump_to_merge_point();
        assert_eq!(app.drill_stack.len(), 1);
        assert_eq!(app.list_state.selected(), Some(0), "the header row");
        assert_eq!(
            app.status_message.as_deref(),
            Some("Merged via hash1 subject-1 (the merge of this view). M: back")
        );
        // Outside a view nothing changed: the merge on the mainline.
        app.drill_back();
        app.select_commit_idx(6);
        app.jump_to_merge_point();
        assert_eq!(app.selected_commit_index(), Some(1));
        assert!(app.status_message.as_deref().unwrap().starts_with("Merged via hash1 subject-1"));
        assert!(!app.status_message.as_deref().unwrap().contains("view"));
    }

    /// The selected commit is what the actions work on; a row that is no
    /// commit gives none.
    #[test]
    fn selected_commit_is_none_on_rows_that_are_no_commit() {
        let mut app = app_with(merge_chain(), "feat-selected");
        app.set_working_tree(dirty_files());
        app.collapsed_merges.insert("hash1".into());
        app.rebuild_visible();
        // W, 0, 1, +2, 4, 5
        let selected: Vec<Option<usize>> = (0..app.visible.len())
            .map(|row| {
                app.list_state.select(Some(row));
                assert_eq!(
                    app.selected_commit().map(|commit| commit.hash.clone()),
                    app.selected_commit_index().map(|idx| format!("hash{idx}"))
                );
                app.selected_commit_index()
            })
            .collect();
        assert_eq!(selected, [None, Some(0), Some(1), None, Some(4), Some(5)]);
        app.list_state.select(None);
        assert_eq!(app.selected_commit_index(), None);
        app.list_state.select(Some(99));
        assert!(app.selected_commit().is_none(), "beyond the list");
    }

    /// The header of a merge view is the merge: it is the selected commit
    /// there (for details and copy), though `select_commit_idx` — used by
    /// the actions that put the cursor on a commit — looks at rows only.
    #[test]
    fn header_of_a_merge_view_is_the_selected_commit() {
        let mut app = app_with(merge_chain(), "feat-header");
        app.select_commit_idx(1);
        app.drill_into_selected();
        assert!(matches!(app.visible[0], VisibleRow::DrillHeader { idx: 1, .. }));
        assert_eq!(app.selected_commit_index(), Some(1));
        app.list_state.select(Some(2));
        app.select_commit_idx(1);
        assert_eq!(app.list_state.selected(), Some(2), "the header is no row to go to");
        app.select_commit_idx(0);
        assert_eq!(app.list_state.selected(), Some(2), "nor is a commit outside the view");
        app.select_commit_idx(2);
        assert_eq!(app.list_state.selected(), Some(1));
    }

    #[test]
    fn moves_on_an_empty_list_select_nothing() {
        let mut app = app_with(Vec::new(), "feat-empty");
        assert!(app.visible.is_empty());
        app.list_state.select(None);
        app.move_down();
        app.move_top();
        app.move_bottom();
        app.move_page_down(10);
        app.move_page_up(10);
        app.move_halfway(true);
        assert_eq!(app.list_state.selected(), None);
        app.jump_labeled(true);
        app.jump_parent_or_child(true);
        app.toggle_collapse();
        app.drill_into_selected();
        assert!(app.drill_stack.is_empty() && app.collapsed_merges.is_empty());
        assert!(app.selected_commit().is_none());
    }

    /// With nothing selected yet, the first move selects the first row.
    #[test]
    fn first_move_selects_the_first_row() {
        for step in 0..3 {
            let mut app = app_with(linear(5), "feat-first-move");
            app.list_state.select(None);
            match step {
                0 => app.move_down(),
                1 => app.move_page_down(3),
                _ => app.move_page_up(3),
            }
            assert_eq!(app.list_state.selected(), Some(0), "step {step}");
        }
    }

    /// A page of zero rows (a list one row high) still moves by one.
    #[test]
    fn page_of_zero_rows_moves_one_row() {
        let mut app = app_with(linear(5), "feat-page-zero");
        app.list_state.select(Some(2));
        app.move_page_down(0);
        assert_eq!(app.list_state.selected(), Some(3));
        app.move_page_up(0);
        assert_eq!(app.list_state.selected(), Some(2));
    }

    /// The merge that brought a commit in is not known before the whole
    /// history is: a merge further down could be the one.
    #[test]
    fn merge_point_is_unknown_while_the_history_loads() {
        let mut app = app_with(merge_chain(), "feat-merge-point-loading");
        app.history_loading = true;
        assert_eq!(app.merge_point_of(3), None);
        assert!(app.merge_points.is_none(), "nothing is computed and kept");
        app.history_loading = false;
        assert_eq!(app.merge_point_of(3), Some(1));
        assert_eq!(app.merge_point_of(2), Some(1));
        for mainline in [0, 1, 4, 5] {
            assert_eq!(app.merge_point_of(mainline), None, "commit {mainline}");
        }
        assert_eq!(app.merge_point_of(99), None, "no such commit");
    }

    /// The merge points are computed for one list: a new list drops them.
    #[test]
    fn new_commits_drop_what_was_computed_for_the_old_ones() {
        let mut app = app_with(merge_chain(), "feat-reset-cache");
        assert_eq!(app.merge_point_of(3), Some(1));
        assert_eq!(app.branch_indices_for("hash1"), vec![2, 3]);
        assert!(app.merge_points.is_some() && !app.branch_commit_cache.is_empty());
        app.reset_graph_cache();
        assert!(app.merge_points.is_none() && app.branch_commit_cache.is_empty());
        assert!(app.prefix_writer.is_none());
        assert_eq!(app.branch_indices_for("no-such-hash"), Vec::<usize>::new());
    }

    /// `M` after the list changed under it: said, not guessed.
    #[test]
    fn jump_back_says_when_the_commit_is_gone() {
        let mut app = app_with(merge_chain(), "feat-jump-back-gone");
        app.select_commit_idx(1);
        app.merge_jump_origin = Some("no-longer-there".into());
        app.jump_back_from_merge_point();
        assert_eq!(
            app.status_message.as_deref(),
            Some("The commit m jumped from is no longer in the list.")
        );
        assert_eq!(app.selected_commit_index(), Some(1));
        assert_eq!(app.merge_jump_origin, None, "forgotten");
    }

    /// The view decides which graph is computed; the simple view has none.
    #[test]
    fn graph_is_computed_for_the_view_that_draws_one() {
        use crate::app::models::CommitListView;
        let mut app = app_with(merge_chain(), "feat-graph-engines");
        app.commit_list_view = CommitListView::Simple;
        app.ensure_graph_prefixes_for_visible_range(0, 6);
        assert!(app.commits.iter().all(|commit| commit.graph_prefix.is_empty()));
        assert_eq!(app.prefix_writer, None);

        app.commit_list_view = CommitListView::Graph;
        app.ensure_graph_prefixes_for_visible_range(0, 6);
        assert_eq!(app.prefix_writer, Some(crate::git::GraphEngineKind::Classic));
        assert!(app.commits.iter().all(|commit| !commit.graph_prefix.is_empty()));
        assert!(app.commits[1].graph_prefix.contains('M'), "the merge node");

        app.commit_list_view = CommitListView::Focused;
        app.ensure_graph_prefixes_for_visible_range(0, 6);
        assert_eq!(app.prefix_writer, Some(crate::git::GraphEngineKind::Tree));
        assert!(app.commits.iter().all(|commit| !commit.graph_prefix.is_empty()));
    }

    /// A collapsed branch, a merge view and a filter each give the rows a
    /// graph of their own (the hidden commits leave no lane behind).
    #[test]
    fn masked_rows_get_a_graph_of_their_own() {
        let mut app = app_with(merge_chain(), "feat-graph-masked");
        app.select_commit_idx(1);
        app.toggle_collapse();
        app.ensure_graph_prefixes_for_visible_range(0, app.visible.len());
        for row in &app.visible {
            if let VisibleRow::Commit { idx, prefix_override, .. } = row {
                assert!(prefix_override.is_some(), "commit {idx} has no graph");
            }
        }
        assert!(app.masked_prefixes_ready);
        app.toggle_collapse();
        assert!(!app.masked_prefixes_ready, "the rows changed");
        for row in &app.visible {
            if let VisibleRow::Commit { prefix_override, .. } = row {
                assert!(prefix_override.is_none(), "the plain list reads the commits");
            }
        }
    }

    /// Hiding the diff pane takes the focus back to the list and drops
    /// what was selected with the mouse; showing it keeps a selection.
    #[test]
    fn toggling_the_diff_pane_resets_scroll_and_focus() {
        let mut app = app_with(linear(3), "feat-toggle-diff");
        app.list_state.select(Some(1));
        app.text_selection = Some(Default::default());
        app.toggle_commit_diff();
        assert!(app.show_commit_diff);
        assert!(app.text_selection.is_some());
        app.commit_diff_scroll = 9;
        app.commit_diff_info_scroll = 9;
        app.commit_list_focus = CommitListFocus::DiffInfo;
        app.toggle_commit_diff();
        assert!(!app.show_commit_diff);
        assert_eq!((app.commit_diff_scroll, app.commit_diff_info_scroll), (0, 0));
        assert_eq!(app.commit_list_focus, CommitListFocus::List);
        assert!(app.text_selection.is_none());
        // No repository here: the diff could not be read, and says so.
        app.toggle_commit_diff();
        app.settle_details();
        let lines = &app.commit_diff_cache["hash1"];
        assert!(lines[0].starts_with("Error loading diff:"), "{lines:?}");
    }
}

/// Apps over made-up commits, keys and drawn screens for the tests of the
/// commit list: its features, its keys, its mouse and its drawing.
#[cfg(test)]
pub(crate) mod testing {
    use crate::app::App;
    use crate::git::CommitInfo;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::layout::Rect;

    /// Commit `idx` ("hash<idx>", "subject-<idx>") with these parents.
    pub(crate) fn commit(idx: usize, parents: Vec<usize>) -> CommitInfo {
        CommitInfo {
            hash: format!("hash{idx}"),
            message: format!("subject-{idx}"),
            full_message: Some(format!("subject-{idx}\n\nbody of {idx}")),
            author_name: format!("Author {idx}"),
            author_email: format!("a{idx}@example.com"),
            timestamp: 1_700_000_000 - idx as i64 * 3600,
            offset_minutes: 0,
            is_merge: parents.len() > 1,
            parent_indices: Some(parents),
            graph_prefix: String::new(),
            graph_prefix_lanes: Vec::new(),
        }
    }

    /// `len` commits in one line, newest first.
    pub(crate) fn linear(len: usize) -> Vec<CommitInfo> {
        (0..len)
            .map(|i| commit(i, if i + 1 < len { vec![i + 1] } else { vec![] }))
            .collect()
    }

    /// A merge on the mainline:
    ///   0 head -> [1]
    ///   1 M    -> [4, 2]   merge of the side branch (2, 3)
    ///   2 side -> [3]
    ///   3 side -> [4]
    ///   4 base -> [5]
    ///   5 root -> []
    pub(crate) fn merge_chain() -> Vec<CommitInfo> {
        [vec![1], vec![4, 2], vec![3], vec![4], vec![5], vec![]]
            .into_iter()
            .enumerate()
            .map(|(i, parents)| commit(i, parents))
            .collect()
    }

    /// An app showing `commits`, history fully loaded, HEAD on the first.
    /// The directory is no repository: nothing here asks git.
    pub(crate) fn app_with(commits: Vec<CommitInfo>, name: &str) -> App {
        let dir = std::env::temp_dir().join(format!("ghh-list-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(dir.clone(), true);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        // The tests start from the list alone and open the diff pane
        // (shown by default) where they are about it.
        app.show_commit_diff = false;
        // Nothing is left behind in the temp folder: whatever asks git
        // later gets "no repository" from a missing folder just as well.
        let _ = std::fs::remove_dir(&dir);
        app.apply_progressive_commits(commits, "test.apply");
        app.head_hash = app.commits.first().map(|commit| commit.hash.clone());
        // "Loading initial history...": it is loaded.
        app.status_message = None;
        app
    }

    /// Something staged, something not, something untracked: enough for
    /// the "Uncommitted changes" row.
    pub(crate) fn dirty_files() -> Vec<crate::git::FileStatus> {
        use crate::git::StageState;
        [
            ("a.rs", StageState::Staged, 'M'),
            ("b.rs", StageState::Unstaged, 'M'),
            ("c.rs", StageState::Untracked, '?'),
        ]
        .into_iter()
        .map(|(path, stage_state, status_char)| crate::git::FileStatus {
            path: path.into(),
            stage_state,
            status_char,
        })
        .collect()
    }

    pub(crate) fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    /// One key, as the event loop hands it over. True when it quits.
    pub(crate) fn press(app: &mut App, code: KeyCode) -> bool {
        app.process_key(key(code))
    }

    pub(crate) fn press_all(app: &mut App, codes: &[KeyCode]) {
        for code in codes {
            press(app, *code);
        }
    }

    /// The terminal size the layout code sees in this test thread.
    pub(crate) fn set_screen(width: u16, height: u16) {
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, width, height))));
    }

    /// Draws the app on a `width` x `height` terminal (the layout code is
    /// told the same size).
    pub(crate) fn draw(app: &mut App, width: u16, height: u16) -> ratatui::buffer::Buffer {
        use ratatui::{Terminal, backend::TestBackend};
        set_screen(width, height);
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| crate::ui::render(frame, app))
            .unwrap();
        terminal.backend().buffer().clone()
    }

    /// The text of each row of a drawn buffer.
    pub(crate) fn rows_of(buffer: &ratatui::buffer::Buffer) -> Vec<String> {
        let area = buffer.area;
        (area.y..area.bottom())
            .map(|y| {
                (area.x..area.right())
                    .map(|x| buffer[(x, y)].symbol())
                    .collect()
            })
            .collect()
    }

    /// The rows of the app drawn on a `width` x `height` terminal.
    pub(crate) fn screen(app: &mut App, width: u16, height: u16) -> Vec<String> {
        rows_of(&draw(app, width, height))
    }
}

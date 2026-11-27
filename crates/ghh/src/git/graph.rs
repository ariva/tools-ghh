//! The classic commit graph (`git log --graph` style, the `Graph` view):
//! every open branch line keeps a column, a new line takes the first free
//! one. Also the two questions about topology the commit list asks: which
//! commits a merge brought in, and through which merge a commit reached the
//! mainline.

use crate::git::models::CommitInfo;
use std::collections::HashMap;

/// Parents as list positions; none while they are not resolved yet.
fn parent_indices(commit: &CommitInfo) -> &[usize] {
    commit.parent_indices.as_deref().unwrap_or(&[])
}

// ── lanes of one row ─────────────────────────────────────────────────────────

/// Working buffers of [`render_and_advance_lanes`], kept between rows so a
/// row costs no allocation of its own. Nothing in them outlives a row.
#[derive(Default)]
struct LaneScratch {
    /// Per lane: was a line running through it before this row.
    old_occupied: Vec<bool>,
    /// Lanes that were waiting for this row's commit.
    expecting: Vec<usize>,
    /// Lanes of the second and later parents of a merge, the commit's own
    /// lane left out.
    merge_lanes: Vec<usize>,
}

/// Draws the graph cells of one row and moves the lane state past it.
///
/// `columns[lane]` is the list position of the commit that lane's line is
/// going down to; `None` is a free lane. `resolved_parents` are the row's
/// parents as list positions, first parent first.
///
/// Returns the cells (one char per lane, a space between lanes) and, per
/// char, the lane number that picks its colour (255 = no colour).
fn render_and_advance_lanes(
    columns: &mut Vec<Option<usize>>,
    commit_idx: usize,
    is_merge: bool,
    resolved_parents: &[usize],
    scratch: &mut LaneScratch,
) -> (String, Vec<u8>) {
    scratch.old_occupied.clear();
    scratch
        .old_occupied
        .extend(columns.iter().map(Option::is_some));
    scratch.expecting.clear();
    for (idx, lane) in columns.iter().enumerate() {
        if *lane == Some(commit_idx) {
            scratch.expecting.push(idx);
        }
    }

    // The commit sits on the leftmost lane waiting for it. Nobody waiting
    // (no row above leads here): the first free lane, or a new one on the right.
    let commit_lane = if scratch.expecting.is_empty() {
        if let Some(pos) = columns.iter().position(|h| h.is_none()) {
            pos
        } else {
            columns.push(None);
            columns.len() - 1
        }
    } else {
        scratch.expecting[0]
    };

    // Other lines waiting for the same commit end here.
    for &lane in scratch.expecting.get(1..).unwrap_or(&[]) {
        columns[lane] = None;
    }

    while columns.len() <= commit_lane {
        columns.push(None);
    }
    // The line goes on to the first parent; a root commit frees the lane.
    columns[commit_lane] = resolved_parents.first().copied();

    // Each further parent of a merge joins the lane already going to it,
    // or opens one.
    scratch.merge_lanes.clear();
    for &parent in resolved_parents.iter().skip(1) {
        let lane = if let Some(pos) = columns.iter().position(|h| *h == Some(parent)) {
            pos
        } else if let Some(pos) = columns.iter().position(|h| h.is_none()) {
            columns[pos] = Some(parent);
            pos
        } else {
            columns.push(Some(parent));
            columns.len() - 1
        };
        if lane != commit_lane && !scratch.merge_lanes.contains(&lane) {
            scratch.merge_lanes.push(lane);
        }
    }

    // Render. The connector of a merge runs from the commit to its
    // farthest side lane on each side.
    let num_lanes = columns
        .len()
        .max(scratch.old_occupied.len())
        .max(commit_lane + 1);
    let left_merge = scratch
        .merge_lanes
        .iter()
        .copied()
        .filter(|&lane| lane < commit_lane)
        .min();
    let right_merge = scratch
        .merge_lanes
        .iter()
        .copied()
        .filter(|&lane| lane > commit_lane)
        .max();

    let mut prefix = String::with_capacity(num_lanes.saturating_mul(2).saturating_sub(1));
    let mut lanes: Vec<u8> = Vec::with_capacity(num_lanes.saturating_mul(2).saturating_sub(1));
    for lane in 0..num_lanes {
        let active_before = scratch.old_occupied.get(lane).copied().unwrap_or(false)
            && !scratch.expecting.contains(&lane);
        let active_after = columns.get(lane).and_then(|h| h.as_ref()).is_some();
        let merge_here = scratch.merge_lanes.contains(&lane);
        let between_left = left_merge
            .map(|left| lane > left && lane < commit_lane)
            .unwrap_or(false);
        let between_right = right_merge
            .map(|right| lane > commit_lane && lane < right)
            .unwrap_or(false);

        let (ch, color_lane) = if lane == commit_lane {
            // 'M' for every merge, even when its side lanes are hidden (e.g.
            // drill view) — the glyph marks collapsibility, like TreeEngine.
            (if is_merge { 'M' } else { '*' }, commit_lane.min(254) as u8)
        } else if merge_here {
            (
                if lane < commit_lane { '┌' } else { '┐' },
                lane.min(254) as u8,
            )
        } else if between_left || between_right {
            ('─', commit_lane.min(254) as u8)
        } else if active_before || active_after {
            ('│', lane.min(254) as u8)
        } else {
            (' ', 255u8)
        };

        // Lane numbers above 254 share a colour: 255 means no lane.
        prefix.push(ch);
        lanes.push(color_lane);
        if lane < num_lanes - 1 {
            prefix.push(' ');
            lanes.push(255u8);
        }
    }

    // Free lanes on the right would only widen the next rows.
    while columns.last() == Some(&None) {
        columns.pop();
    }

    (prefix, lanes)
}

/// Compute a `graph_prefix` string for each commit representing the ASCII graph
/// using lane tracking (columns). Each lane is one active branch.
#[allow(dead_code)]
pub fn compute_graph_prefixes(commits: &mut [CommitInfo]) {
    let mut columns: Vec<Option<usize>> = Vec::new();
    let len = commits.len();
    extend_graph_prefixes(commits, 0, len, &mut columns);
}

/// Cap stored/rendered graph width. Terminals can't usefully show more than
/// ~32 lanes, but wide repos produce prefixes of 300+ lanes; storing them all
/// cost ~250 MB on a 568k-commit repo. The engines' internal lane state stays
/// full-width, so topology past the cap remains correct.
pub(crate) const MAX_GRAPH_PREFIX_CHARS: usize = 64;

/// Cuts a row's graph cells to [`MAX_GRAPH_PREFIX_CHARS`] and gives back
/// the memory the buffers do not use. Every engine runs its rows through
/// here before they are stored.
pub(crate) fn cap_graph_prefix(prefix: &mut String, lanes: &mut Vec<u8>) {
    if lanes.len() > MAX_GRAPH_PREFIX_CHARS {
        lanes.truncate(MAX_GRAPH_PREFIX_CHARS);
        *prefix = prefix.chars().take(MAX_GRAPH_PREFIX_CHARS).collect();
    }
    // Push-grown buffers carry ~2x slack; these live for the whole session,
    // one pair per commit.
    lanes.shrink_to_fit();
    prefix.shrink_to_fit();
}

// ── whole list, and a list with hidden rows ──────────────────────────────────

/// Writes the graph cells of the commits in `start..end` (clamped to the
/// list). `columns` is the lane state left by the rows before `start`:
/// empty for row 0, and the same vector on every later call, in order.
/// Needs `parent_indices` filled for the range.
pub fn extend_graph_prefixes(
    commits: &mut [CommitInfo],
    start: usize,
    end: usize,
    columns: &mut Vec<Option<usize>>,
) {
    let mut scratch = LaneScratch::default();
    extend_graph_prefixes_with_scratch(commits, start, end, columns, &mut scratch);
}

/// [`extend_graph_prefixes`] with the row buffers handed in.
fn extend_graph_prefixes_with_scratch(
    commits: &mut [CommitInfo],
    start: usize,
    end: usize,
    columns: &mut Vec<Option<usize>>,
    scratch: &mut LaneScratch,
) {
    let end = end.min(commits.len());
    for (idx, commit) in commits.iter_mut().enumerate().take(end).skip(start) {
        let (prefix, lanes) = render_and_advance_lanes(
            columns,
            idx,
            commit.is_merge,
            parent_indices(commit),
            scratch,
        );
        let (mut prefix, mut lanes) = (prefix, lanes);
        cap_graph_prefix(&mut prefix, &mut lanes);
        commit.graph_prefix = prefix;
        commit.graph_prefix_lanes = lanes;
    }
}

/// The commits a merge brought in: ancestors of its second parent (and
/// further ones) that are not ancestors of its first parent.
///
/// Both ancestries are walked together, in list order, and the walk stops
/// once everything still open is known from the first-parent side (as
/// `git merge-base` does). So the cost follows the size of the branch, not
/// of the history — a merge view asks this for every merge inside it.
/// Needs the list in topological order (parents after children), which
/// `git log` gives with both `--topo-order` and `--date-order`.
///
/// Empty when `merge_idx` is not a merge, is outside the list, or the
/// branch was already part of the mainline. The result is in list order.
pub fn find_branch_commit_indices(commits: &[CommitInfo], merge_idx: usize) -> Vec<usize> {
    // Per commit: from which side of the merge it has been reached so far.
    const PRIMARY: u8 = 1;
    const SECONDARY: u8 = 2;

    let Some(merge) = commits.get(merge_idx) else {
        return vec![];
    };
    let parents = parent_indices(merge);
    if parents.len() < 2 {
        return vec![];
    }

    use std::cmp::Reverse;
    use std::collections::BinaryHeap;
    let mut flags: HashMap<usize, u8> = HashMap::new();
    // Smallest index first = newest first: a commit is popped only after
    // all its children in the walk.
    let mut heap: BinaryHeap<Reverse<usize>> = BinaryHeap::new();
    // Unpopped commits reached only from the secondary side; 0 → done.
    let mut pending = 0usize;

    // Marks `idx` as reached from the sides in `add`, queues it on first
    // sight and keeps `pending` right.
    let bump = |flags: &mut HashMap<usize, u8>,
                heap: &mut BinaryHeap<Reverse<usize>>,
                pending: &mut usize,
                idx: usize,
                add: u8| {
        let entry = flags.entry(idx).or_insert(0);
        let old = *entry;
        let new = old | add;
        if new == old {
            return;
        }
        *entry = new;
        if old == 0 {
            heap.push(Reverse(idx));
            if new & PRIMARY == 0 {
                *pending += 1;
            }
        } else if old & PRIMARY == 0 && new & PRIMARY != 0 {
            *pending -= 1;
        }
    };

    bump(&mut flags, &mut heap, &mut pending, parents[0], PRIMARY);
    for &p in &parents[1..] {
        bump(&mut flags, &mut heap, &mut pending, p, SECONDARY);
    }

    let mut branch: Vec<usize> = Vec::new();
    while pending > 0 {
        let Some(Reverse(idx)) = heap.pop() else {
            break;
        };
        let f = flags[&idx];
        // Popped without the primary mark: no path from the first parent
        // leads here, the commit belongs to the branch.
        if f & PRIMARY == 0 {
            pending -= 1;
            branch.push(idx);
        }
        if let Some(c) = commits.get(idx) {
            for &p in parent_indices(c) {
                bump(&mut flags, &mut heap, &mut pending, p, f);
            }
        }
    }

    branch
}

/// Graph cells for a list with hidden rows (a collapsed merge, a view of
/// part of the list). The lanes are laid out as if the hidden commits did
/// not exist: an edge into a hidden commit goes on to its nearest visible
/// first-parent ancestor.
///
/// Walks the visible rows from the top (the lanes of a row depend on all
/// rows above it) and calls `on_visible(commit_idx, cells, colours)` for
/// those whose position among the visible rows is in
/// `visible_start..visible_end`. Keeps no state between calls.
pub fn for_each_visible_prefix_in_window<F>(
    commits: &[CommitInfo],
    hidden_flags: &[bool],
    visible_start: usize,
    visible_end: usize,
    mut on_visible: F,
) where
    F: FnMut(usize, String, Vec<u8>),
{
    // Per commit: -2 = not asked yet, -1 = no visible ancestor, else the
    // list position of the answer.
    let mut nearest_visible_cache: Vec<isize> = vec![-2; commits.len()];

    /// The commit itself when it is visible, else its nearest visible
    /// ancestor along first parents. `None` when the chain ends first.
    fn nearest_visible_idx(
        idx: usize,
        commits: &[CommitInfo],
        hidden_flags: &[bool],
        cache: &mut [isize],
        depth: u32,
    ) -> Option<usize> {
        // Recursion guard: past 500 hidden commits in a row the edge is
        // dropped instead of risking the stack.
        if depth > 500 {
            return None;
        }
        match cache[idx] {
            -2 => {}
            -1 => return None,
            cached => return Some(cached as usize),
        }
        if !hidden_flags[idx] {
            cache[idx] = idx as isize;
            return Some(idx);
        }
        let c = commits.get(idx)?;
        let resolved = nearest_visible_idx(
            *parent_indices(c).first()?,
            commits,
            hidden_flags,
            cache,
            depth + 1,
        );
        cache[idx] = resolved.map(|i| i as isize).unwrap_or(-1);
        resolved
    }

    let mut columns: Vec<Option<usize>> = Vec::new();
    let mut scratch = LaneScratch::default();
    let mut visible_pos = 0usize;

    for (idx, commit) in commits.iter().enumerate() {
        // Hidden commits must not touch the lane state: parent edges of
        // visible commits already resolve past them (nearest_visible_idx),
        // and feeding them in leaves stale lanes that widen visible rows
        // (e.g. a drill scope with a large hidden gap between its rows).
        if hidden_flags.get(idx).copied().unwrap_or(false) {
            continue;
        }
        let resolved_parents: Vec<usize> = parent_indices(commit)
            .iter()
            .filter_map(|&parent_idx| {
                nearest_visible_idx(
                    parent_idx,
                    commits,
                    hidden_flags,
                    &mut nearest_visible_cache,
                    0,
                )
            })
            .collect();
        let (prefix, lanes) = render_and_advance_lanes(
            &mut columns,
            idx,
            commit.is_merge,
            &resolved_parents,
            &mut scratch,
        );

        if visible_pos >= visible_start && visible_pos < visible_end {
            let (mut prefix, mut lanes) = (prefix, lanes);
            cap_graph_prefix(&mut prefix, &mut lanes);
            on_visible(idx, prefix, lanes);
        }
        visible_pos += 1;
        if visible_pos >= visible_end {
            break;
        }
    }
}

// ── merge points ─────────────────────────────────────────────────────────────

/// For every commit, the merge that brought it to the mainline — in a
/// GitHub-style flow, its "Merge pull request #N" commit.
///
/// The mainline is the first-parent chain from `head_idx`. From each
/// commit of that chain, oldest first, all ancestors that have no stamp
/// yet get that commit as their stamp. `u32::MAX` means: on the mainline
/// itself, committed directly. One pass, O(commits + edges): compute it
/// once and keep it.
///
/// Other values are list positions. A commit not reachable from `head_idx`
/// keeps 0, and so does every commit when `head_idx` is outside the list.
pub fn compute_merge_points(commits: &[crate::git::CommitInfo], head_idx: usize) -> Vec<u32> {
    const DIRECT: u32 = u32::MAX;
    let n = commits.len();
    let mut merged_via = vec![0u32; n];
    let mut stamped = vec![false; n];
    if n == 0 || head_idx >= n {
        return merged_via;
    }

    // First-parent chain from HEAD = the mainline.
    let mut chain = Vec::new();
    let mut on_chain = vec![false; n];
    let mut cursor = Some(head_idx);
    while let Some(idx) = cursor {
        if on_chain[idx] {
            break; // corrupt topology guard
        }
        on_chain[idx] = true;
        merged_via[idx] = DIRECT;
        stamped[idx] = true;
        chain.push(idx);
        cursor = commits[idx]
            .parent_indices
            .as_ref()
            .and_then(|parents| parents.first().copied());
    }

    // Oldest mainline point first: ancestors reached from an older point were
    // merged there; later chain commits must not re-stamp them.
    let mut stack: Vec<usize> = Vec::new();
    for &chain_idx in chain.iter().rev() {
        let Some(parents) = commits[chain_idx].parent_indices.as_ref() else {
            continue;
        };
        stack.extend(parents.iter().copied().filter(|&p| !stamped[p]));
        while let Some(idx) = stack.pop() {
            if stamped[idx] {
                continue;
            }
            stamped[idx] = true;
            merged_via[idx] = chain_idx as u32;
            if let Some(parents) = commits[idx].parent_indices.as_ref() {
                stack.extend(parents.iter().copied().filter(|&p| !stamped[p]));
            }
        }
    }
    merged_via
}

#[cfg(test)]
mod tests {
    use super::{
        compute_merge_points, find_branch_commit_indices, for_each_visible_prefix_in_window,
    };
    use crate::git::models::CommitInfo;

    /// A commit that is only its place in the graph; `parents` are list
    /// positions.
    fn commit(parents: Vec<usize>) -> CommitInfo {
        let is_merge = parents.len() > 1;
        CommitInfo {
            hash: String::new(),
            message: String::new(),
            full_message: None,
            author_name: String::new(),
            author_email: String::new(),
            timestamp: 0,
            offset_minutes: 0,
            parent_indices: Some(parents),
            is_merge,
            graph_prefix: String::new(),
            graph_prefix_lanes: Vec::new(),
        }
    }

    /// The commits of a merge are those only its second parent leads to; a
    /// row that is not a merge, or not in the list, has none.
    #[test]
    fn branch_indices_unique_to_merged_branch() {
        // 0 = merge(1, 2); branch: 2 -> 3, both off mainline 1 -> 4 -> 5.
        let commits = vec![
            commit(vec![1, 2]),
            commit(vec![4]),
            commit(vec![3]),
            commit(vec![4]),
            commit(vec![5]),
            commit(vec![]),
        ];
        assert_eq!(find_branch_commit_indices(&commits, 0), vec![2, 3]);
        // Non-merge and out-of-range: empty.
        assert_eq!(find_branch_commit_indices(&commits, 1), Vec::<usize>::new());
        assert_eq!(
            find_branch_commit_indices(&commits, 99),
            Vec::<usize>::new()
        );
    }

    #[test]
    fn branch_indices_exclude_commits_reachable_from_primary() {
        // 0 = merge(1, 2); secondary 2's parent 3 is also on the mainline
        // (1 -> 3), so only 2 is unique to the branch.
        let commits = vec![
            commit(vec![1, 2]),
            commit(vec![3]),
            commit(vec![3]),
            commit(vec![]),
        ];
        assert_eq!(find_branch_commit_indices(&commits, 0), vec![2]);
    }

    #[test]
    fn branch_indices_empty_when_branch_already_merged() {
        // 0 = merge(1, 2) where 2 is an ancestor of 1 — nothing unique.
        let commits = vec![commit(vec![1, 2]), commit(vec![2]), commit(vec![])];
        assert_eq!(find_branch_commit_indices(&commits, 0), Vec::<usize>::new());
    }

    /// Hidden commits between two visible rows leave no lane behind: the
    /// visible rows stay one line wide.
    #[test]
    fn hidden_gap_does_not_widen_visible_rows() {
        // Drill-like mask: 0 and 1 visible, a hidden linear run 2..=5, then 6
        // visible. 1's parent resolves through the gap to 6.
        let commits = vec![
            commit(vec![1]),
            commit(vec![2]),
            commit(vec![3]),
            commit(vec![4]),
            commit(vec![5]),
            commit(vec![6]),
            commit(vec![]),
        ];
        let hidden = vec![false, false, true, true, true, true, false];
        let mut out: Vec<(usize, String)> = Vec::new();
        for_each_visible_prefix_in_window(&commits, &hidden, 0, 3, |idx, prefix, _| {
            out.push((idx, prefix));
        });
        assert_eq!(out.len(), 3);
        // A single line, no stale lanes from the hidden run.
        for (idx, prefix) in &out {
            assert_eq!(prefix, "*", "row {idx} must stay single-lane");
        }
    }

    /// A commit is stamped with the merge that brought it to the mainline,
    /// and an older merge keeps its commits when a newer one reaches them
    /// too.
    ///
    /// Topology (index = row, HEAD = 0, first parent listed first):
    ///   0 M3 -> [1]        mainline
    ///   1 M2 -> [4, 2]     merge of PR branch (2,3)
    ///   2 pr  -> [3]
    ///   3 pr  -> [4]
    ///   4 M1 -> [6, 5]     merge of older PR (5)
    ///   5 old -> [6]
    ///   6 root
    #[test]
    fn merge_points_find_the_pr_merge() {
        let commits = vec![
            commit(vec![1]),
            commit(vec![4, 2]),
            commit(vec![3]),
            commit(vec![4]),
            commit(vec![6, 5]),
            commit(vec![6]),
            commit(vec![]),
        ];
        let mp = compute_merge_points(&commits, 0);
        const DIRECT: u32 = u32::MAX;
        assert_eq!(mp[0], DIRECT); // mainline
        assert_eq!(mp[1], DIRECT);
        assert_eq!(mp[4], DIRECT);
        assert_eq!(mp[6], DIRECT);
        assert_eq!(mp[2], 1); // PR commits -> merged via M2
        assert_eq!(mp[3], 1);
        assert_eq!(mp[5], 4); // older PR -> merged via M1, NOT re-stamped by M2
    }
}

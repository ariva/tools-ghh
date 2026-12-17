//! Commit history: loading the commit list (order from `git rev-list`,
//! the commits read through gitoxide, see `commit_reader.rs`), what a commit changed (stats, diff, patch, file
//! search), and the two rewrites done in-process — editing a commit and
//! squashing a range.

use crate::git::error::{Error, Result};
use crate::git::raw_commit::{RawCommit, Role, message_text};
use crate::git::models::{CommitDetails, CommitInfo, CommitStats, RefKind, RefLabel};
use chrono::{NaiveDate, NaiveDateTime};
use git2::{Oid, Repository, Signature, Sort, Time};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

// ── refs, counts, commit-graph ───────────────────────────────────────────────

/// Where the time of one batch of [`load_commits_progressive`] went. Ends up
/// in the startup performance metrics.
#[derive(Debug, Default)]
pub struct ProgressiveLoadTimings {
    /// Opening the repository and starting `git rev-list`. Only on the first
    /// batch; `None` on the later ones.
    pub git_spawn: Option<Duration>,
    /// Allocating the buffers. Only on the first batch, like `git_spawn`.
    pub data_init: Option<Duration>,
    /// Reading hashes and commit metadata since the previous batch.
    pub read_parse: Duration,
    /// Resolving parents and copying the list for a partial batch. Zero for
    /// the final batch: it hands over the list itself.
    pub snapshot_clone: Duration,
    /// Not measured: always zero.
    pub process_wait: Duration,
}

/// Map of full commit hash → refs pointing at it (local/remote branches, tags).
/// Annotated tags are peeled to their target commit, like gitk does.
pub fn load_ref_labels(repo_path: &Path) -> HashMap<String, Vec<RefLabel>> {
    let mut map: HashMap<String, Vec<RefLabel>> = HashMap::new();
    // A repository that cannot be read has no labels: the list is drawn
    // without them, no error.
    // `discover`: a folder inside the repository has the labels too.
    let Ok(repo) = Repository::discover(repo_path) else {
        return map;
    };
    let head_branch = repo
        .head()
        .ok()
        .filter(|h| h.is_branch())
        .and_then(|h| h.shorthand().map(String::from));
    let Ok(refs) = repo.references() else {
        return map;
    };
    for r in refs.flatten() {
        let kind = if r.is_branch() {
            RefKind::Branch
        } else if r.is_remote() {
            RefKind::RemoteBranch
        } else if r.is_tag() {
            RefKind::Tag
        } else {
            continue; // notes, stashes and other refs are not shown
        };
        let Some(name) = r.shorthand().map(String::from) else {
            continue;
        };
        let Ok(commit) = r.peel_to_commit() else {
            continue;
        };
        let is_head = kind == RefKind::Branch && head_branch.as_deref() == Some(name.as_str());
        map.entry(commit.id().to_string())
            .or_default()
            .push(RefLabel {
                name,
                kind,
                is_head,
            });
    }
    for labels in map.values_mut() {
        // HEAD branch first, then branches < remotes < tags, then by name.
        labels.sort_by(|a, b| {
            b.is_head
                .cmp(&a.is_head)
                .then(a.kind.cmp(&b.kind))
                .then(a.name.cmp(&b.name))
        });
    }
    map
}

/// Number of commits reachable from `HEAD`, counted by git itself: known
/// long before the whole list is loaded. An error on a branch without
/// commits.
pub fn count_head_commits(repo_path: &Path) -> Result<usize> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["rev-list", "--count", "HEAD"])
        .output()?;
    if !output.status.success() {
        return Err(Error::command("git rev-list --count", &output.stderr));
    }
    Ok(String::from_utf8(output.stdout)?.trim().parse()?)
}

/// Writes a commit-graph file when the repository has none, so the next
/// history walk starts faster. `Ok(true)` when one was written, `Ok(false)`
/// when one (single file or split chain) was already there.
pub fn ensure_commit_graph(repo_path: &Path) -> Result<bool> {
    if has_commit_graph(repo_path)? {
        return Ok(false);
    }

    let output = Command::new("git")
        .args(["-c", "commitGraph.generationVersion=1"])
        .arg("-C")
        .arg(repo_path)
        .args(["commit-graph", "write", "--reachable"])
        .output()?;
    if !output.status.success() {
        return Err(Error::command("git commit-graph write", &output.stderr));
    }
    Ok(true)
}

/// The repository has a commit-graph: a single file or a split chain.
fn has_commit_graph(repo_path: &Path) -> Result<bool> {
    let monolithic = resolve_git_path(repo_path, "objects/info/commit-graph")?;
    let split_chain = resolve_git_path(repo_path, "objects/info/commit-graphs/commit-graph-chain")?;
    Ok(monolithic.is_file() || split_chain.is_file())
}

/// Git can put the history in topological order without walking all of
/// it first: there is a commit-graph and `core.commitGraph` does not
/// switch it off. Without one `git rev-list --topo-order` prints nothing
/// until it has seen every commit — seconds on a very large repository.
/// False also when it cannot be told.
pub fn commit_graph_usable(repo_path: &Path) -> bool {
    let switched_off = Repository::discover(repo_path)
        .and_then(|repo| repo.config())
        .and_then(|config| config.get_bool("core.commitGraph"))
        .is_ok_and(|on| !on);
    !switched_off && has_commit_graph(repo_path).unwrap_or(false)
}

/// The newest `count` commits of HEAD in git's default order (by commit
/// date, as the walk meets them). Unlike an ordered walk this starts at
/// once on any repository: for a first page to show while the ordered
/// list is not there yet. Parents outside the result are left out of
/// `parent_indices`.
pub fn load_newest_commits(repo_path: &Path, count: usize) -> Result<Vec<CommitInfo>> {
    let repo = Repository::discover(repo_path)?;
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["rev-list", "-n", &count.to_string(), "HEAD"])
        .output()?;
    // A branch without commits: rev-list fails, the history is empty.
    let oids: Vec<Oid> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| Oid::from_str(line.trim()).ok())
        .collect();
    let index: HashMap<Oid, usize> = oids.iter().enumerate().map(|(i, oid)| (*oid, i)).collect();
    let mut commits = Vec::with_capacity(oids.len());
    for oid in oids {
        let (mut info, parents) = read_commit_info(&repo, oid)?;
        info.parent_indices = Some(
            parents
                .iter()
                .filter_map(|parent| index.get(parent).copied())
                .collect(),
        );
        commits.push(info);
    }
    Ok(commits)
}

/// Absolute path of a file inside the git directory, as git itself resolves
/// it (a linked worktree keeps its objects in the main repository).
fn resolve_git_path(repo_path: &Path, git_path: &str) -> Result<std::path::PathBuf> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args([
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            git_path,
        ])
        .output()?;
    if !output.status.success() {
        return Err(Error::command("git rev-parse", &output.stderr));
    }
    Ok(std::path::PathBuf::from(
        String::from_utf8(output.stdout)?.trim(),
    ))
}

/// Commit-list ordering. [`CommitSort::Topo`] is the default and matches what
/// gitk shows out of the box (gitk reorders `git log` output itself); [`CommitSort::Date`]
/// is gitk's "Strictly sort by date" option.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CommitSort {
    /// A branch's commits stay together; children always above parents.
    #[default]
    Topo,
    /// Newest first across branches, children still above their parents.
    Date,
}

impl CommitSort {
    /// The same order for the libgit2 walk used when `git rev-list` fails.
    fn libgit2_sorting(self) -> Sort {
        match self {
            Self::Topo => Sort::TOPOLOGICAL,
            Self::Date => Sort::TOPOLOGICAL | Sort::TIME,
        }
    }

    /// The `git rev-list` flag that gives this order.
    fn rev_list_arg(self) -> &'static str {
        match self {
            Self::Topo => "--topo-order",
            Self::Date => "--date-order",
        }
    }

    /// The other order.
    pub fn toggled(self) -> Self {
        match self {
            Self::Topo => Self::Date,
            Self::Date => Self::Topo,
        }
    }

    /// Short label for the title bar and status messages.
    pub fn label(self) -> &'static str {
        match self {
            Self::Topo => "topo",
            Self::Date => "date",
        }
    }
}

/// Full hash of the commit `HEAD` resolves to, or `None` on an unborn branch.
pub fn head_commit_hash(repo_path: &Path) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["rev-parse", "--verify", "--quiet", "HEAD"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let hash = String::from_utf8(output.stdout).ok()?.trim().to_string();
    (!hash.is_empty()).then_some(hash)
}

// ── loading the commit list ──────────────────────────────────────────────────

/// The whole history of `HEAD` in one blocking call, parents resolved. Used
/// to reload the list after an action; startup uses
/// [`load_commits_progressive`] directly. Empty on a branch without commits.
pub fn load_commits(repo_path: &Path, sort: CommitSort) -> Result<Vec<CommitInfo>> {
    let mut full_history = None;
    if load_commits_progressive(repo_path, sort, &[], |commits, complete, _| {
        if complete {
            full_history = Some(commits);
        }
        true
    })
    .is_ok()
    {
        return Ok(full_history.unwrap_or_default());
    }
    // The hybrid walk failed (no `git` to run, for one): walk with libgit2
    // alone.
    load_commits_limit_via_libgit2(repo_path, sort, None).map(|(commits, _)| commits)
}

/// The list row of one commit plus the ids of its parents. Cheap fields
/// only: the e-mail and the full message are read when something asks for
/// them, and `parent_indices` stays `None` until the caller resolves the ids
/// to list positions.
pub(crate) fn read_commit_info(repo: &Repository, oid: Oid) -> Result<(CommitInfo, Vec<Oid>)> {
    let commit = repo.find_commit(oid)?;
    let author = commit.author();
    let time = author.when();
    Ok((
        CommitInfo {
            hash: oid.to_string(),
            message: String::from_utf8_lossy(commit.summary_bytes().unwrap_or(b"")).into_owned(),
            full_message: None,
            author_name: String::from_utf8_lossy(author.name_bytes()).into_owned(),
            author_email: String::new(),
            timestamp: time.seconds(),
            offset_minutes: time.offset_minutes(),
            parent_indices: None,
            is_merge: commit.parent_count() > 1,
            graph_prefix: String::new(),
            graph_prefix_lanes: Vec::new(),
        },
        commit.parent_ids().collect(),
    ))
}

/// Loads the history in two parts. `git rev-list` gives the order of the
/// commits: sorting needs the whole history in memory, and a child process
/// gives that memory back when it exits; its first lines also arrive in
/// milliseconds. libgit2 then reads each commit's data in this process
/// (the first small batches one by one, the bulk on parallel workers).
/// Parents are stored as list indices, so the UI never asks git about
/// topology again.
///
/// `emit(commits, complete, timings)` is called once per entry of
/// `checkpoints` (ascending list lengths) with a copy of the list so far,
/// then once with the full list and `complete = true`. Each batch starts
/// with the commits of the one before, in the same order. When `emit`
/// returns `false` for a partial batch the load stops there. A history
/// shorter than a checkpoint skips it; a branch without commits gives one
/// empty, complete batch.
pub fn load_commits_progressive<F>(
    repo_path: &Path,
    sort: CommitSort,
    checkpoints: &[usize],
    mut emit: F,
) -> Result<()>
where
    F: FnMut(Vec<CommitInfo>, bool, ProgressiveLoadTimings) -> bool,
{
    use std::io::BufRead;
    let open_started = Instant::now();
    // No repository here: the error of libgit2, as before gitoxide.
    Repository::discover(repo_path)?;
    // The commits are read through gitoxide where it can, the way libgit2
    // reads them (`git/commit_reader.rs`).
    let reader = super::commit_reader::HistoryReader::open(repo_path);
    let mut first_rows = reader.thread();
    let mut child = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .arg("rev-list")
        .arg(sort.rev_list_arg())
        .arg("HEAD")
        .stdout(std::process::Stdio::piped())
        // On a branch without commits rev-list only complains: no lines,
        // an empty history.
        .stderr(std::process::Stdio::null())
        .spawn()?;
    let stdout = child.stdout.take().ok_or(Error::NoRevListOutput)?;
    let mut lines = std::io::BufReader::new(stdout).lines();
    let git_spawn = open_started.elapsed();

    let init_started = Instant::now();
    let mut commits: Vec<CommitInfo> =
        Vec::with_capacity(checkpoints.last().copied().unwrap_or(1024));
    let mut parent_oids: Vec<Vec<Oid>> = Vec::with_capacity(commits.capacity());
    let mut oid_to_index: HashMap<Oid, usize> = HashMap::new();
    let mut next_checkpoint = 0;
    let data_init = init_started.elapsed();
    let mut startup_timings = Some((git_spawn, data_init));
    let mut read_parse_started = Instant::now();

    // Re-run per emit: commits near the bottom of a batch reference parents
    // that haven't been walked yet; the next emit picks them up. Cost is a
    // hash lookup per parent, three emits total.
    let resolve_parents = |commits: &mut [CommitInfo],
                           parent_oids: &[Vec<Oid>],
                           oid_to_index: &HashMap<Oid, usize>| {
        for (commit, parents) in commits.iter_mut().zip(parent_oids) {
            commit.parent_indices = Some(
                parents
                    .iter()
                    .filter_map(|oid| oid_to_index.get(oid).copied())
                    .collect(),
            );
        }
    };

    // Serial phase: stream the small checkpoint batches for instant first paint.
    while next_checkpoint < checkpoints.len() {
        let Some(line) = lines.next() else {
            break;
        };
        let Ok(oid) = Oid::from_str(line?.trim()) else {
            continue;
        };
        let (info, parents) = first_rows.read(oid)?;
        commits.push(info);
        parent_oids.push(parents);
        oid_to_index.insert(oid, commits.len() - 1);

        if commits.len() == checkpoints[next_checkpoint] {
            let read_parse = read_parse_started.elapsed();
            let clone_started = Instant::now();
            resolve_parents(&mut commits, &parent_oids, &oid_to_index);
            let snapshot = commits.clone();
            let snapshot_clone = clone_started.elapsed();
            let (git_spawn, data_init) = startup_timings
                .take()
                .map(|(spawn, init)| (Some(spawn), Some(init)))
                .unwrap_or_default();
            if !emit(
                snapshot,
                false,
                ProgressiveLoadTimings {
                    git_spawn,
                    data_init,
                    read_parse,
                    snapshot_clone,
                    process_wait: Duration::ZERO,
                },
            ) {
                // The caller does not want the rest.
                return Ok(());
            }
            next_checkpoint += 1;
            read_parse_started = Instant::now();
        }
    }

    // Bulk phase: drain the remaining OIDs (23 MB of hex lines on a 568k
    // repo — order only), then read commit metadata in parallel. The
    // workers share the object database; chunks keep walk order, so batch
    // prefixes stay stable.
    let remaining: Vec<Oid> = lines
        .map_while(std::result::Result::ok)
        .filter_map(|line| Oid::from_str(line.trim()).ok())
        .collect();
    let _ = child.wait();
    let serial_len = commits.len();
    if !remaining.is_empty() {
        let workers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(1, 8);
        let chunk_size = remaining.len().div_ceil(workers).max(1);
        // Workers fill preallocated slices in place — no per-chunk result
        // vectors, so bulk loading never holds two copies of the history.
        let total = serial_len + remaining.len();
        commits.resize_with(total, CommitInfo::placeholder);
        parent_oids.resize_with(total, Vec::new);
        let statuses: Vec<Result<()>> = std::thread::scope(|s| {
            let mut commit_tail = &mut commits[serial_len..];
            let mut parent_tail = &mut parent_oids[serial_len..];
            let mut handles = Vec::new();
            for slice in remaining.chunks(chunk_size) {
                let (commit_chunk, commit_rest) = commit_tail.split_at_mut(slice.len());
                let (parent_chunk, parent_rest) = parent_tail.split_at_mut(slice.len());
                commit_tail = commit_rest;
                parent_tail = parent_rest;
                let reader = &reader;
                handles.push(s.spawn(move || -> Result<()> {
                    let mut rows = reader.thread();
                    for (i, &oid) in slice.iter().enumerate() {
                        let (info, parents) = rows.read(oid)?;
                        commit_chunk[i] = info;
                        parent_chunk[i] = parents;
                    }
                    Ok(())
                }));
            }
            handles
                .into_iter()
                .map(|handle| handle.join().expect("history reader thread panicked"))
                .collect()
        });
        // The first worker error fails the whole load.
        for status in statuses {
            status?;
        }
        for (offset, oid) in remaining.iter().enumerate() {
            oid_to_index.insert(*oid, serial_len + offset);
        }
    }

    resolve_parents(&mut commits, &parent_oids, &oid_to_index);
    let read_parse = read_parse_started.elapsed();
    tracing::info!("history: {} commits read by {}", commits.len(), reader.report());
    let (git_spawn, data_init) = startup_timings
        .take()
        .map(|(spawn, init)| (Some(spawn), Some(init)))
        .unwrap_or_default();
    emit(
        commits,
        true,
        ProgressiveLoadTimings {
            git_spawn,
            data_init,
            read_parse,
            snapshot_clone: Duration::ZERO,
            process_wait: Duration::ZERO,
        },
    );
    Ok(())
}

/// True when `next` starts with the commits of `current`, in the same
/// order: a later batch may only add rows below what is already shown.
pub(crate) fn has_stable_commit_prefix(current: &[CommitInfo], next: &[CommitInfo]) -> bool {
    current.len() <= next.len()
        && current
            .iter()
            .zip(next)
            .all(|(current, next)| current.hash == next.hash)
}

/// Fallback loader: the same list from a libgit2 walk alone, no `git`
/// process. Stops after `limit` commits when one is given; the flag says
/// whether history went on past the limit. Parents outside the loaded part
/// are left out of `parent_indices`.
fn load_commits_limit_via_libgit2(
    repo_path: &Path,
    sort: CommitSort,
    limit: Option<usize>,
) -> Result<(Vec<CommitInfo>, bool)> {
    let repo = Repository::discover(repo_path)?;
    let mut revwalk = repo.revwalk()?;
    revwalk.push_head()?;
    revwalk.set_sorting(sort.libgit2_sorting())?;

    let mut commits = Vec::new();
    let mut commit_oids: Vec<Oid> = Vec::new();
    let mut parent_oids: Vec<Vec<Oid>> = Vec::new();
    let mut has_more = false;
    for oid_result in revwalk {
        if limit.is_some_and(|limit| commits.len() >= limit) {
            has_more = true;
            break;
        }
        let oid = oid_result?;
        let commit = repo.find_commit(oid)?;
        let author = commit.author();
        let time = author.when();

        let hash = oid.to_string();
        let message = String::from_utf8_lossy(commit.summary_bytes().unwrap_or(b"")).into_owned();
        let is_merge = commit.parent_count() > 1;
        let commit_parent_oids: Vec<Oid> = commit.parent_ids().collect();

        commits.push(CommitInfo {
            hash,
            message,
            full_message: None,
            author_name: String::from_utf8_lossy(author.name_bytes()).into_owned(),
            author_email: String::new(),
            timestamp: time.seconds(),
            offset_minutes: time.offset_minutes(),
            parent_indices: Some(Vec::new()),
            is_merge,
            graph_prefix: String::new(),
            graph_prefix_lanes: Vec::new(),
        });
        commit_oids.push(oid);
        parent_oids.push(commit_parent_oids);
    }

    // Parents come after their children in the walk, so they can only be
    // resolved once every row is known.
    let oid_to_index: HashMap<Oid, usize> = commit_oids
        .iter()
        .enumerate()
        .map(|(idx, oid)| (*oid, idx))
        .collect();
    for (idx, commit) in commits.iter_mut().enumerate() {
        commit.parent_indices = Some(
            parent_oids[idx]
                .iter()
                .filter_map(|oid| oid_to_index.get(oid).copied())
                .collect(),
        );
    }
    Ok((commits, has_more))
}

// ── one commit: details, file search ─────────────────────────────────────────

/// How a file pattern typed in the search is read. Case never counts.
/// With a leading `/` it is a path from the top of the repository.
/// Without one it is found anywhere in the tree, whole names only:
/// `docker/README.md` is also `crates/x/docker/README.md`. A file or a
/// folder can be meant. A pattern that starts with `:` is a pathspec of
/// git's own and goes through as typed.
///
/// `(path, anywhere)`; `None` for a pathspec of git's own.
fn read_file_pattern(pattern: &str) -> Option<(&str, bool)> {
    if pattern.starts_with(':') {
        return None;
    }
    match pattern.strip_prefix('/') {
        Some(path) => Some((path, false)),
        None => Some((pattern, true)),
    }
}

/// The pathspecs `git log` takes for the file patterns of a search.
fn cli_pathspecs(patterns: &[&str]) -> Vec<String> {
    let mut specs = Vec::new();
    for pattern in patterns {
        match read_file_pattern(pattern) {
            None => specs.push((*pattern).to_string()),
            Some((path, false)) => specs.push(format!(":(icase,top){path}")),
            // Every folder is looked into: git cannot skip any, which
            // costs minutes on a huge repository. A glob does not take
            // what is inside a folder it matches: the second pathspec does.
            Some((name, true)) => {
                specs.push(format!(":(icase,top,glob)**/{name}"));
                specs.push(format!(":(icase,top,glob)**/{name}/**"));
            }
        }
    }
    specs
}

/// The same patterns for libgit2, which knows no pathspec magic: its `*`
/// goes over `/`, and case is left out by a flag of the caller.
fn lib_pathspecs(patterns: &[String]) -> Vec<String> {
    let mut specs = Vec::new();
    for pattern in patterns {
        match read_file_pattern(pattern) {
            None | Some((_, false)) => {
                specs.push(pattern.strip_prefix('/').unwrap_or(pattern).to_string());
            }
            Some((name, true)) => {
                specs.extend([
                    name.to_string(),
                    format!("{name}/*"),
                    format!("*/{name}"),
                    format!("*/{name}/*"),
                ]);
            }
        }
    }
    specs
}

/// What happened to the file(s) matching `patterns` in `hash`, vs its first
/// parent: A(dded) M(odified) D(eleted) R(enamed). None when the commit
/// touched no matching file. Rename detection on; first matching delta wins.
pub fn file_status_in_commit(
    repo_path: &Path,
    hash: &str,
    patterns: &[String],
) -> Result<Option<char>> {
    let repo = Repository::discover(repo_path)?;
    let commit = repo
        .revparse_single(hash)
        .map_err(|_| Error::CommitNotFound(hash.to_string()))?
        .peel_to_commit()?;
    let tree = commit.tree()?;
    let parent_tree = match commit.parent(0) {
        Ok(parent) => Some(parent.tree()?),
        Err(_) => None, // root commit: diff against the empty tree
    };
    let mut options = git2::DiffOptions::new();
    options.ignore_case(true);
    for pattern in lib_pathspecs(patterns) {
        options.pathspec(pattern);
    }
    let mut diff = repo.diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), Some(&mut options))?;
    let mut find = git2::DiffFindOptions::new();
    find.renames(true);
    diff.find_similar(Some(&mut find))?;
    let status = diff.deltas().next().map(|delta| match delta.status() {
        git2::Delta::Added | git2::Delta::Copied => 'A',
        git2::Delta::Deleted => 'D',
        git2::Delta::Renamed => 'R',
        _ => 'M',
    });
    Ok(status)
}

/// Index of the first of `paths` a file search for `patterns` matches,
/// by the rules `file_status_in_commit` finds the commit with.
pub fn first_matching_path<'a>(
    patterns: &[String],
    paths: impl IntoIterator<Item = &'a str>,
) -> Option<usize> {
    let spec = git2::Pathspec::new(lib_pathspecs(patterns)).ok()?;
    paths
        .into_iter()
        .position(|path| spec.matches_path(Path::new(path), git2::PathspecFlags::IGNORE_CASE))
}

/// Author e-mail of a commit; empty when it has none. The list does not
/// carry it, so it is read when the details or the edit popup need it.
pub fn get_commit_author_email(repo_path: &Path, hash: &str) -> Result<String> {
    let repo = Repository::discover(repo_path)?;
    let oid = repo
        .revparse_single(hash)
        .map_err(|_| Error::CommitNotFound(hash.to_string()))?;
    let commit = oid.peel_to_commit()?;
    Ok(String::from_utf8_lossy(commit.author().email_bytes()).into_owned())
}

/// The name of the author, readable also when the commit is not UTF-8.
pub fn get_commit_author_name(repo_path: &Path, hash: &str) -> Result<String> {
    let repo = Repository::discover(repo_path)?;
    let commit = repo.revparse_single(hash).map_err(|_| Error::CommitNotFound(hash.to_string()))?.peel_to_commit()?;
    Ok(super::raw_commit::author_text(repo_path, &commit))
}

/// The whole commit message, subject and body. The list only carries the
/// subject.
pub fn get_commit_full_message(repo_path: &Path, hash: &str) -> Result<String> {
    let repo = Repository::discover(repo_path)?;
    let oid = repo
        .revparse_single(hash)
        .map_err(|_| Error::CommitNotFound(hash.to_string()))?;
    let commit = oid.peel_to_commit()?;
    Ok(message_text(repo_path, &commit))
}

/// Hashes of the commits that touched a file matching `patterns` — the
/// file search of the commit list.
/// How a pattern is read: `read_file_pattern`.
/// Multiple pathspecs are a union: a commit matches if it touched any of them.
///
/// `diff_filter` keeps only one kind of change (`A`, `M`, `D`, `R`).
///
/// `range` limits the walk to those revisions (`"<merge>^1..<merge>"`: the
/// commits a merge brought in); `None` walks every branch and tag.
pub fn matching_commit_hashes_for_file(
    repo_path: &Path,
    patterns: &[&str],
    full_history: bool,
    diff_filter: Option<char>,
    range: Option<&str>,
) -> Result<HashSet<String>> {
    let output = file_search_command(repo_path, patterns, full_history, diff_filter, range).output()?;
    if !output.status.success() {
        return Err(Error::command("git file search", &output.stderr));
    }
    Ok(parse_hash_lines(&output.stdout, full_history))
}

/// The `git log` of a file search, ready to run.
fn file_search_command(
    repo_path: &Path,
    patterns: &[&str],
    full_history: bool,
    diff_filter: Option<char>,
    range: Option<&str>,
) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(repo_path).arg("log");
    command.arg(range.unwrap_or("--all"));
    // --full-history: without it git's history simplification drops merge
    // commits from pathspec logs, so file search misses merges that touch
    // the file (found via 366029b in big-dummy-repo). Slower; the popup
    // checkbox can turn it off.
    if full_history {
        command.arg("--full-history");
    }
    // A/M/D/R action filter; rename detection must be on for R.
    if let Some(action) = diff_filter {
        command.arg(format!("--diff-filter={action}"));
        if action == 'R' {
            command.arg("-M");
        }
    }
    // Under each hash the files of the search the commit changed, a merge
    // against its first parent: the diff ghh shows. --full-history also
    // names every merge that differs from a side parent only (a branch
    // forked before the change); those have no file line and are left
    // out by `FoundCommits`.
    // Only with --full-history: asking for the diff of merges makes git
    // give up its quick walk (linux: 11 s instead of 0.7 s), and without
    // it git names no merge of that kind anyway.
    if full_history {
        command.args(["--diff-merges=first-parent", "--name-only"]);
    }
    command.args(["--format=@%H", "--"]).args(cli_pathspecs(patterns));
    command
}

/// A file search over every branch and tag that runs beside the caller:
/// `git log` as a child process and a thread that reads what it prints.
/// On a large repository git needs seconds for one file and minutes for a
/// glob. Dropping the value stops git.
pub struct FileSearch {
    /// Shared with the reading thread, so that `stop` can reach it.
    child: std::sync::Arc<std::sync::Mutex<std::process::Child>>,
    rx: std::sync::mpsc::Receiver<FileSearchStep>,
}

/// What the reading thread of a [`FileSearch`] sends.
enum FileSearchStep {
    /// Hashes git has printed since the last step, newest commit first.
    Found(Vec<String>),
    /// git is done; its error when it failed. Nothing follows.
    Ended(Result<()>),
}

/// Hashes are handed on when this many have come, or after `BATCH_WAIT`:
/// the first match of a search that takes minutes is there at once.
const BATCH_HASHES: usize = 500;
const BATCH_WAIT: std::time::Duration = std::time::Duration::from_millis(50);

impl FileSearch {
    /// Start git; the arguments are those of
    /// [`matching_commit_hashes_for_file`] without a range.
    pub fn start(
        repo_path: &Path,
        patterns: &[&str],
        full_history: bool,
        diff_filter: Option<char>,
    ) -> Result<Self> {
        use std::process::Stdio;
        let mut command = file_search_command(repo_path, patterns, full_history, diff_filter, None);
        command.stdin(Stdio::null());
        Self::read(command, full_history)
    }

    /// A search that finds nothing and does not end until it is dropped:
    /// a git that waits for input it never gets. For tests that say
    /// themselves what git has found so far.
    #[cfg(test)]
    pub fn waiting(repo_path: &Path) -> Result<Self> {
        let mut command = Command::new("git");
        command.arg("-C").arg(repo_path).args(["cat-file", "--batch"]);
        command.stdin(std::process::Stdio::piped());
        Self::read(command, false)
    }

    /// Run `command` and read the commits it finds, beside the caller.
    /// `needs_file`: see `FoundCommits`.
    fn read(mut command: Command, needs_file: bool) -> Result<Self> {
        use std::io::{BufRead, Read};
        use std::process::Stdio;
        let mut child = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        let child = std::sync::Arc::new(std::sync::Mutex::new(child));
        let (tx, rx) = std::sync::mpsc::channel();
        let waited = std::sync::Arc::clone(&child);
        std::thread::spawn(move || {
            // The hashes first, to their end: git writes its few words of
            // error only when it gives up, and then closes both.
            let mut read = Ok(());
            let mut found = FoundCommits { needs_file, waits: None };
            let mut batch: Vec<String> = Vec::new();
            let mut sent: Option<std::time::Instant> = None;
            for line in stdout.into_iter().flat_map(|out| std::io::BufReader::new(out).lines()) {
                match line.map(|line| found.line(&line)) {
                    Ok(Some(hash)) => batch.push(hash),
                    Ok(None) => continue,
                    Err(err) => {
                        read = Err(err);
                        break;
                    }
                }
                if batch.len() >= BATCH_HASHES || sent.is_none_or(|at| at.elapsed() >= BATCH_WAIT) {
                    sent = Some(std::time::Instant::now());
                    // Nobody listens any more: the search was dropped.
                    if tx.send(FileSearchStep::Found(std::mem::take(&mut batch))).is_err() {
                        return;
                    }
                }
            }
            if !batch.is_empty() {
                let _ = tx.send(FileSearchStep::Found(batch));
            }
            let mut said = Vec::new();
            if let Some(mut err) = stderr {
                let _ = err.read_to_end(&mut said);
            }
            let status = waited.lock().map(|mut child| child.wait());
            let result = match (read, status) {
                (Ok(()), Ok(Ok(status))) if status.success() => Ok(()),
                (Err(err), _) | (_, Ok(Err(err))) => Err(err.into()),
                _ => Err(Error::command("git file search", &said)),
            };
            let _ = tx.send(FileSearchStep::Ended(result));
        });
        Ok(Self { child, rx })
    }

    /// What has come since the last call: the hashes git has printed,
    /// and, once git is done, how it ended (`None` while it still runs).
    /// Asked again after the end, it says that the search ended.
    pub fn take(&self) -> (Vec<String>, Option<Result<()>>) {
        let mut found = Vec::new();
        loop {
            match self.rx.try_recv() {
                Ok(FileSearchStep::Found(hashes)) => found.extend(hashes),
                Ok(FileSearchStep::Ended(result)) => return (found, Some(result)),
                Err(std::sync::mpsc::TryRecvError::Empty) => return (found, None),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    let gone = Error::command("git file search", b"ended without a result");
                    return (found, Some(Err(gone)));
                }
            }
        }
    }

    /// Kill git. The lock is held by the thread only while git is on its
    /// way out, and then there is nothing to kill.
    fn stop(&self) {
        if let Ok(mut child) = self.child.try_lock() {
            let _ = child.kill();
        }
    }
}

impl Drop for FileSearch {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Reads what `file_search_command` prints: `@<hash>`, then the files
/// the commit changed. A commit is found when a file follows its hash.
struct FoundCommits {
    /// A commit counts only with a file line under its hash (the search
    /// was run with --full-history). Without: every hash counts.
    needs_file: bool,
    /// The hash read last, while no file has followed it.
    waits: Option<String>,
}

impl FoundCommits {
    /// The next line of git's output; the hash of a commit that is now
    /// known to have changed a file of the search.
    fn line(&mut self, line: &str) -> Option<String> {
        match line.strip_prefix('@') {
            Some(hash) if hash.len() == 40 && hash.chars().all(|ch| ch.is_ascii_hexdigit()) => {
                self.waits = Some(hash.to_string());
                match self.needs_file {
                    true => None,
                    false => self.waits.take(),
                }
            }
            _ if line.is_empty() => None,
            _ => self.waits.take(),
        }
    }
}

/// The commits found in the whole output of `file_search_command`.
fn parse_hash_lines(stdout: &[u8], needs_file: bool) -> HashSet<String> {
    let mut found = FoundCommits { needs_file, waits: None };
    String::from_utf8_lossy(stdout)
        .lines()
        .filter_map(|line| found.line(line))
        .collect()
}

/// Every file of the working tree git knows or would add: tracked ones and
/// untracked ones that are not ignored. Offered as suggestions in the file
/// search.
pub fn list_repo_files(repo_path: &Path) -> Result<Vec<String>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["ls-files", "--cached", "--others", "--exclude-standard"])
        .output()?;
    if !output.status.success() {
        return Err(Error::command("git file list", &output.stderr));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| !line.is_empty())
        .map(ToOwned::to_owned)
        .collect())
}

/// Fills `parent_indices` (and `is_merge`) for the commits in `start..end`
/// that do not have them yet. Parents that are not in `commits` are left
/// out. Does nothing, and opens nothing, when the range is already filled.
pub fn populate_commit_parents(
    repo_path: &Path,
    commits: &mut [CommitInfo],
    start: usize,
    end: usize,
) -> Result<()> {
    let end = end.min(commits.len());
    if commits[start.min(end)..end]
        .iter()
        .all(|commit| commit.parent_indices.is_some())
    {
        return Ok(());
    }

    let repo = Repository::discover(repo_path)?;
    let hash_to_index: HashMap<String, usize> = commits
        .iter()
        .enumerate()
        .map(|(idx, commit)| (commit.hash.clone(), idx))
        .collect();
    for commit in commits.iter_mut().take(end).skip(start) {
        if commit.parent_indices.is_some() {
            continue;
        }
        let oid =
            Oid::from_str(&commit.hash).map_err(|_| Error::CommitNotFound(commit.hash.clone()))?;
        let git_commit = repo.find_commit(oid)?;
        let parent_hashes: Vec<String> = git_commit.parent_ids().map(|id| id.to_string()).collect();
        commit.parent_indices = Some(
            parent_hashes
                .iter()
                .filter_map(|hash| hash_to_index.get(hash).copied())
                .collect(),
        );
        commit.is_merge = parent_hashes.len() > 1;
    }
    Ok(())
}

// ── history rewrites ─────────────────────────────────────────────────────────

/// `target` and the commits up to `head` that have it below them, newest
/// first. A side branch merged in above that does not have it is not in
/// it: it stays as it is. Asked of git: libgit2 would sort the whole
/// history for it (linux, for a commit with one above it: 1.3 s, and
/// 20 s where there is no commit-graph).
pub(super) fn chain_above(repo_path: &Path, target: Oid, head: Oid) -> Result<Vec<Oid>> {
    let (target_hash, head_hash) = (target.to_string(), head.to_string());
    if !crate::git::is_ancestor(repo_path, &target_hash, &head_hash) {
        return Err(Error::NotInBranchHistory(target_hash[..7].to_string()));
    }
    let range = format!("{target_hash}..{head_hash}");
    let above = super::staging::cli(repo_path, &["rev-list", "--topo-order", "--ancestry-path", &range])?;
    let above = above.lines().map(|hash| Ok(Oid::from_str(hash)?));
    above.chain(std::iter::once(Ok(target))).collect()
}

/// Rewrites one commit of the current branch: message, author name, author
/// e-mail and date, each kept as it is when `None`. Every commit above it is
/// recreated on top, byte for byte but for its parents and its signature,
/// so all their hashes change; then the branch (or a detached `HEAD`) is moved to the new tip.
/// No tree changes, so the index and the working tree are not touched. The
/// old commits stay in the object store, which is what undo goes back to.
///
/// Fails when `target_hash` is not reachable from `HEAD`.
pub fn modify_commit(
    repo_path: &Path,
    target_hash: &str,
    new_message: Option<&str>,
    new_author_name: Option<&str>,
    new_author_email: Option<&str>,
    new_date: Option<&str>,
) -> Result<()> {
    let repo = Repository::discover(repo_path)?;

    let target_oid = repo
        .revparse_single(target_hash)
        .map_err(|_| Error::CommitNotFound(target_hash.to_string()))?
        .peel_to_commit()?
        .id();

    let head = repo.head()?;
    let head_oid = head.target().ok_or(Error::HeadNotDirect)?;

    // Everything from HEAD down to the target gets a new hash. Oldest
    // first: a commit can only be recreated after its parents. Index 0 is
    // the target, the only commit whose fields change.
    let mut commits_to_rewrite = chain_above(repo_path, target_oid, head_oid)?;
    commits_to_rewrite.reverse();

    // Old hash → the hash of its rewritten copy.
    let mut oid_map: HashMap<Oid, Oid> = HashMap::new();

    for (i, &old_oid) in commits_to_rewrite.iter().enumerate() {
        let mut commit = RawCommit::read(&repo, old_oid)?;
        commit.move_onto(&oid_map);
        if i == 0 {
            if new_message.is_some() || new_author_name.is_some() || new_author_email.is_some() {
                commit.convert_to_utf8(repo_path, old_oid)?;
            }
            if let Some(message) = new_message {
                commit.set_message(message);
            }
            let old_commit = repo.find_commit(old_oid)?;
            let when = old_commit.author().when();
            if new_author_name.is_some() || new_author_email.is_some() {
                // libgit2 says what is a name and an e-mail, and trims them.
                let checked = Signature::new(new_author_name.unwrap_or("-"), new_author_email.unwrap_or("-"), &when)?;
                let name = new_author_name.and(checked.name());
                let email = new_author_email.and(checked.email());
                commit.set_who(Role::Author, name, email);
            }
            if let Some(date) = new_date {
                let seconds = chrono::Utc::now().timestamp().rem_euclid(60) as u32;
                let time = parse_date_to_git_time(date, when.offset_minutes(), seconds)?;
                // An edited date applies to BOTH dates: tools sorting by
                // committer date (git log --date-order, GitHub) would
                // otherwise still show the old one.
                commit.set_date(Role::Author, &time);
                commit.set_date(Role::Committer, &time);
            }
        }
        commit.unsign();
        // No ref is moved here: the branch moves once, at the end, when
        // every commit exists.
        oid_map.insert(old_oid, commit.write(&repo)?);
    }

    let new_head_oid = oid_map[&head_oid];
    if head.is_branch() {
        let head_ref_name = head.name().ok_or(Error::HeadRefName)?.to_string();
        repo.find_reference(&head_ref_name)?
            .set_target(new_head_oid, "ghh: rewrite commit")?;
    } else {
        repo.set_head_detached(new_head_oid)?;
    }

    Ok(())
}

/// Parse an edited date. Inputs without an explicit seconds part (HH:MM or
/// date-only) get `fill_seconds` (the wall clock's current seconds at edit
/// time), so edited commits never all sit at :00.
fn parse_date_to_git_time(date_str: &str, offset_minutes: i32, fill_seconds: u32) -> Result<Time> {
    let s = date_str.trim();
    let fill_seconds = fill_seconds.min(59);

    if let Ok(ts) = s.parse::<i64>() {
        return Ok(Time::new(ts, offset_minutes));
    }

    // Wall-clock input is in the commit's own timezone (the same one
    // `date_display_text` renders in), not UTC.
    let in_offset = |dt: NaiveDateTime| {
        Time::new(
            dt.and_utc().timestamp() - i64::from(offset_minutes) * 60,
            offset_minutes,
        )
    };

    if let Ok(dt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S") {
        return Ok(in_offset(dt));
    }
    if let Ok(dt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M") {
        return Ok(in_offset(
            dt + chrono::Duration::seconds(i64::from(fill_seconds)),
        ));
    }

    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return Ok(in_offset(d.and_hms_opt(0, 0, fill_seconds).unwrap()));
    }

    Err(Error::InvalidDate(s.to_string()))
}

/// Squash a set of commits (base + squash_hashes) into one commit.
///
/// The new commit has `message`, the author and committer (dates included)
/// of the base, the content of the newest selected commit and the parents
/// of the oldest one. Commits above the range are recreated on top and the
/// branch (or a detached `HEAD`) is moved to the new tip. The content at
/// the tip is the same as before, so the working tree is not touched.
///
/// Refused: an empty selection, the base listed among `squash_hashes`, a
/// commit not reachable from `HEAD`, a merge commit in the selection, a
/// selection with an unselected commit in the middle or with commits of
/// parallel branches, and a branch that starts inside the selection.
pub fn squash_commits(
    repo_path: &Path,
    base_hash: &str,
    squash_hashes: &[String],
    message: &str,
) -> Result<()> {
    if squash_hashes.is_empty() {
        return Err(Error::NothingToSquash);
    }

    let repo = Repository::discover(repo_path)?;

    let base_oid = resolve_commit_oid(&repo, base_hash)
        .map_err(|_| Error::SquashBaseNotFound(base_hash.trim().to_string()))?;

    let squash_oids: Vec<Oid> = squash_hashes
        .iter()
        .map(|hash| {
            resolve_commit_oid(&repo, hash).map_err(|e| Error::SquashCommitNotFound {
                hash: hash.trim().to_string(),
                source: Box::new(e),
            })
        })
        .collect::<Result<_>>()?;
    let squash_set: HashSet<Oid> = squash_oids.iter().copied().collect();

    if squash_set.contains(&base_oid) {
        return Err(Error::SquashBaseIntoItself);
    }

    let all_selected: HashSet<Oid> = squash_set
        .iter()
        .copied()
        .chain(std::iter::once(base_oid))
        .collect();

    let head = repo.head()?;
    let head_oid = head.target().ok_or(Error::HeadNotDirect)?;

    let (tip_oid, oldest_sel_oid) = ends_of_run(&repo, repo_path, &all_selected, head_oid)?;
    // HEAD down to the oldest selected commit, newest first: everything
    // that gets a new hash.
    let mut chain = chain_above(repo_path, oldest_sel_oid, head_oid)?;
    // A branch that starts at a commit that vanishes has nowhere to start
    // from: on the combined commit it would undo the commits it never had.
    for &id in chain.iter().filter(|id| !all_selected.contains(id)) {
        let commit = repo.find_commit(id)?;
        if commit.parent_ids().any(|parent| parent != tip_oid && all_selected.contains(&parent)) {
            return Err(Error::SquashFork { hash: id.to_string()[..7].to_string(), subject: subject_of(&commit) });
        }
    }
    // The newest selected commit already holds the changes of all of them.
    let tip_tree = repo.find_commit(tip_oid)?.tree_id();

    // Oldest first: a commit can only be recreated after its parents.
    chain.reverse();

    // Old hash → the hash that replaces it.
    let mut oid_map: HashMap<Oid, Oid> = HashMap::new();
    let mut new_combined: Option<Oid> = None;

    for &old_oid in &chain {
        if old_oid != oldest_sel_oid && all_selected.contains(&old_oid) {
            // The other selected commits vanish into the combined one. It
            // exists by now: the oldest selected commit came first.
            oid_map.insert(old_oid, new_combined.unwrap());
            continue;
        }
        let mut commit = RawCommit::read(&repo, old_oid)?;
        commit.move_onto(&oid_map);
        if old_oid == oldest_sel_oid {
            // The combined commit takes the place of the oldest selected one.
            let mut base = RawCommit::read(&repo, base_oid)?;
            base.convert_to_utf8(repo_path, base_oid)?;
            commit = base.combined(tip_tree, &commit, message);
        }
        // Above the range: the same commit on its new parents.
        commit.unsign();
        let new_oid = commit.write(&repo)?;
        oid_map.insert(old_oid, new_oid);
        if old_oid == oldest_sel_oid {
            new_combined = Some(new_oid);
        }
    }

    let new_head_oid = oid_map[&head_oid];
    if head.is_branch() {
        let head_ref_name = head.name().ok_or(Error::HeadRefName)?.to_string();
        repo.find_reference(&head_ref_name)?
            .set_target(new_head_oid, "ghh: squash commits")?;
    } else {
        repo.set_head_detached(new_head_oid)?;
    }

    Ok(())
}

/// The newest and the oldest of the commits `selected`, which have to be
/// one run: each the parent of the next. Decided by the parents, not by
/// the place in a sorted list, where a parallel branch can lie between
/// them or next to them.
fn ends_of_run(repo: &Repository, repo_path: &Path, selected: &HashSet<Oid>, head: Oid) -> Result<(Oid, Oid)> {
    let on_branch = |id: &Oid| crate::git::is_ancestor(repo_path, &id.to_string(), &head.to_string());
    let commits = selected.iter().map(|id| Ok(repo.find_commit(*id)?)).collect::<Result<Vec<_>>>()?;
    let parents: HashSet<Oid> = commits.iter().flat_map(|commit| commit.parent_ids()).collect();
    let merge = commits.iter().find(|commit| commit.parent_count() > 1);
    let newest: Vec<Oid> = selected.iter().copied().filter(|id| !parents.contains(id)).collect();
    let oldest: Vec<&git2::Commit> =
        commits.iter().filter(|commit| !commit.parent_ids().any(|parent| selected.contains(&parent))).collect();
    // One run: what is below its newest commit is on the branch with it.
    if let (None, [tip], [first]) = (merge, &newest[..], &oldest[..])
        && on_branch(tip)
    {
        return Ok((*tip, first.id()));
    }
    let found = selected.iter().filter(|id| on_branch(id)).count();
    if found < selected.len() {
        return Err(Error::SquashNotInHistory { found, selected: selected.len() });
    }
    if let Some(merge) = merge {
        return Err(Error::SquashMerge(merge.id().to_string()[..7].to_string()));
    }
    // A hole: the newest part of the selection stands on a commit that is
    // not selected, with all the other parts below.
    let below = |id: Oid, top: Oid| id == top || crate::git::is_ancestor(repo_path, &id.to_string(), &top.to_string());
    if let [tip] = newest.iter().copied().filter(|top| newest.iter().all(|id| below(*id, *top))).collect::<Vec<_>>()[..] {
        let mut commit = repo.find_commit(tip)?;
        while selected.contains(&commit.id()) {
            commit = commit.parent(0)?;
        }
        return Err(Error::SquashGap { hash: commit.id().to_string()[..7].to_string(), subject: subject_of(&commit) });
    }
    Err(Error::SquashParallel)
}

fn subject_of(commit: &git2::Commit) -> String {
    String::from_utf8_lossy(commit.summary_bytes().unwrap_or(b"")).into_owned()
}

/// The id behind a full hash, checked to be a commit of this repository.
/// Short hashes and ref names are not accepted.
fn resolve_commit_oid(repo: &Repository, hash: &str) -> Result<Oid> {
    let normalized = hash.trim();
    let oid = Oid::from_str(normalized).map_err(|source| Error::InvalidHash {
        hash: normalized.to_string(),
        source,
    })?;
    repo.find_commit(oid)
        .map(|_| oid)
        .map_err(Error::CommitUnavailable)
}

// ── what a commit changed ────────────────────────────────────────────────────

/// Files and lines a commit changed against its first parent; a root commit
/// is compared with the empty tree.
pub fn get_commit_stats(repo_path: &Path, hash: &str) -> Result<CommitStats> {
    let repo = Repository::discover(repo_path)?;
    let oid = repo
        .revparse_single(hash)
        .map_err(|_| Error::CommitNotFound(hash.to_string()))?;
    let commit = oid.peel_to_commit()?;
    let tree = commit.tree()?;

    let parent_tree = commit.parent(0).and_then(|p| p.tree()).ok();
    let diff = repo.diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), None)?;

    diff_stats(&diff)
}

/// Files by kind and lines added / deleted of any diff: a commit, the
/// index against HEAD, the working tree against the index.
pub(crate) fn diff_stats(diff: &git2::Diff) -> Result<CommitStats> {
    let lines = diff.stats()?;
    Ok(stats_of(diff, lines.insertions(), lines.deletions()))
}

/// The files of a diff by kind, with line counts the caller has already.
fn stats_of(diff: &git2::Diff, lines_inserted: usize, lines_deleted: usize) -> CommitStats {
    let mut stats = CommitStats {
        lines_inserted,
        lines_deleted,
        ..Default::default()
    };
    for delta in diff.deltas() {
        match delta.status() {
            // An untracked file is a new file that git was not told about yet.
            git2::Delta::Added | git2::Delta::Copied | git2::Delta::Untracked => {
                stats.files_added += 1
            }
            git2::Delta::Deleted => stats.files_deleted += 1,
            _ => stats.files_modified += 1,
        }
    }
    stats
}

/// The diff of a commit against its first parent, as text for the diff
/// pane. A root commit is compared with the empty tree; a commit without
/// changes gives a one-line note instead of an empty text. Binary files are
/// described (size, date) instead of git's "Binary files differ" line.
pub fn get_commit_diff(repo_path: &Path, hash: &str) -> Result<String> {
    let repo = Repository::discover(repo_path)?;
    let (_, diff) = commit_with_diff(&repo, hash)?;
    // Without a limit there is always a text.
    Ok(patch_text(&repo, repo_path, hash, &diff, None)?.text.unwrap_or_default())
}

/// Everything the panes show about a commit and the list does not carry,
/// read in one go: for the background reader of the commit list.
/// `max_diff_lines` is given when the commit is read ahead of the user:
/// a patch longer than this is not built to its end (`diff` is `None`,
/// the rest is still there), and binary files are not described — sizes
/// and pictures cost git calls and time (`binaries_pending`).
pub fn get_commit_details(
    repo_path: &Path,
    hash: &str,
    max_diff_lines: Option<usize>,
) -> Result<CommitDetails> {
    let repo = Repository::discover(repo_path)?;
    let (commit, diff) = commit_with_diff(&repo, hash)?;
    // Comparing the files' contents is the expensive part: the lines are
    // counted while the patch is written, not in a second comparison.
    let patch = patch_text(&repo, repo_path, hash, &diff, max_diff_lines)?;
    let stats = match patch.counted {
        Some((inserted, deleted)) => stats_of(&diff, inserted, deleted),
        None => diff_stats(&diff)?,
    };
    Ok(CommitDetails {
        stats,
        author_email: String::from_utf8_lossy(commit.author().email_bytes()).into_owned(),
        full_message: message_text(repo_path, &commit),
        diff: patch.text,
        binaries_pending: patch.binaries_pending,
    })
}

/// The commit `hash` names and its changes against its first parent (a
/// root commit: against the empty tree).
fn commit_with_diff<'repo>(
    repo: &'repo Repository,
    hash: &str,
) -> Result<(git2::Commit<'repo>, git2::Diff<'repo>)> {
    let commit = repo
        .revparse_single(hash)
        .map_err(|_| Error::CommitNotFound(hash.to_string()))?
        .peel_to_commit()?;
    let tree = commit.tree()?;
    let parent_tree = commit.parent(0).and_then(|p| p.tree()).ok();
    let diff = repo.diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), None)?;
    Ok((commit, diff))
}

/// What one walk over a commit's diff gives.
struct Patch {
    /// As the diff pane shows it. `None`: over the caller's limit.
    text: Option<String>,
    /// Lines added and removed. `None`: the walk stopped at the limit.
    counted: Option<(usize, usize)>,
    /// Binary files are still as git prints them.
    binaries_pending: bool,
}

/// The patch of a commit's diff. With `max_lines`: no text when it has
/// more lines (the walk stops at that line), and binary files are not
/// described.
fn patch_text(
    repo: &Repository,
    repo_path: &Path,
    hash: &str,
    diff: &git2::Diff,
    max_lines: Option<usize>,
) -> Result<Patch> {
    let mut output = String::new();
    let mut lines = 0usize;
    let (mut inserted, mut deleted) = (0usize, 0usize);
    let mut too_long = false;
    let printed = diff.print(git2::DiffFormat::Patch, |_delta, _hunk, line| {
        lines += 1;
        if max_lines.is_some_and(|max| lines > max) {
            too_long = true;
            return false; // ends the walk; `print` then reports an error
        }
        let origin = line.origin();
        match origin {
            '+' => inserted += 1,
            '-' => deleted += 1,
            _ => {}
        }
        // A line that is not UTF-8 is left out.
        if let Ok(content) = std::str::from_utf8(line.content()) {
            let content = content.trim_end_matches('\n').trim_end_matches('\r');
            match origin {
                '+' | '-' | ' ' => {
                    output.push(origin);
                    output.push_str(content);
                    output.push('\n');
                }
                // File and hunk headers carry no +/- marker.
                'F' | 'B' => {
                    output.push_str(&super::file_names::readable_names(content));
                    output.push('\n');
                }
                _ => {
                    output.push_str(content);
                    output.push('\n');
                }
            }
        }
        true
    });
    if too_long {
        return Ok(Patch {
            text: None,
            counted: None,
            binaries_pending: false,
        });
    }
    printed?;
    let counted = Some((inserted, deleted));

    if output.is_empty() {
        output = format!("(no diff for commit {hash})");
    }
    // The sizes of the text files cost no git call: they are there at
    // once, also in a patch read ahead.
    let blobs: Vec<git2::Oid> =
        diff.deltas().flat_map(|delta| [delta.old_file().id(), delta.new_file().id()]).collect();
    let output = super::binary::add_sizes_in(repo, output, false, &blobs);
    if max_lines.is_some() && super::binary::has_binaries(&output) {
        return Ok(Patch {
            text: Some(output),
            counted,
            binaries_pending: true,
        });
    }

    let described = super::binary::describe_binaries(
        repo_path,
        output,
        &super::binary::BinarySides::Revs {
            before: None,
            after: hash.to_string(),
        },
    );
    Ok(Patch {
        text: Some(described),
        counted,
        binaries_pending: false,
    })
}

/// The commit as a patch `git apply` takes: full blob ids and binary
/// content included, a root commit against the empty tree, and never
/// through an external diff tool. For copying to the clipboard.
pub fn get_commit_patch(repo_path: &Path, hash: &str) -> Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args([
            "diff-tree",
            "--root",
            "--no-commit-id",
            "--binary",
            "--full-index",
            "--no-ext-diff",
            "-p",
            hash,
        ])
        .output()?;
    if !output.status.success() {
        return Err(Error::command("git diff-tree", &output.stderr));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::{CommitSort, Sort, has_stable_commit_prefix, parse_date_to_git_time};

    /// A commit-graph is usable when it is there and not switched off.
    /// The newest commits are read without one, newest first.
    #[test]
    fn newest_commits_are_read_without_a_commit_graph() {
        use crate::git::refs::testing::{commit, repo, run};
        let dir = repo("newest-commits");
        commit(&dir, "a.txt", "newer");
        commit(&dir, "a.txt", "newest");
        assert!(!super::commit_graph_usable(&dir));

        let two = super::load_newest_commits(&dir, 2).unwrap();
        let subjects: Vec<&str> = two.iter().map(|c| c.message.as_str()).collect();
        assert_eq!(subjects, ["newest", "newer"]);
        assert_eq!(two[0].parent_indices.as_deref(), Some(&[1usize][..]));
        assert_eq!(two[1].parent_indices.as_deref(), Some(&[][..]), "its parent is not read");
        let all = super::load_newest_commits(&dir, 500).unwrap();
        assert_eq!(all.len(), super::load_commits(&dir, CommitSort::Topo).unwrap().len());

        assert!(super::ensure_commit_graph(&dir).unwrap());
        assert!(super::commit_graph_usable(&dir));
        run(&dir, &["config", "core.commitGraph", "false"]);
        assert!(!super::commit_graph_usable(&dir), "switched off");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// One read gives what the four single readers give. A patch over the
    /// limit is left out; the rest of the details is still there.
    #[test]
    fn details_of_a_commit_are_read_in_one_go_with_a_limit_on_the_patch() {
        use crate::git::refs::testing::{commit, repo, run};
        let dir = repo("details-in-one-go");
        std::fs::write(dir.join("long.txt"), "line\n".repeat(50)).unwrap();
        run(&dir, &["add", "long.txt"]);
        commit(&dir, "a.txt", "fifty lines and one");

        let whole = super::get_commit_details(&dir, "HEAD", None).unwrap();
        assert_eq!(whole.stats, super::get_commit_stats(&dir, "HEAD").unwrap());
        assert_eq!(whole.author_email, "t@t");
        assert_eq!(whole.full_message.trim(), "fifty lines and one");
        let patch = super::get_commit_diff(&dir, "HEAD").unwrap();
        assert_eq!(whole.diff.as_deref(), Some(patch.as_str()));
        let lines = patch.lines().count();

        // The limit counts the lines git hands over; the text has no more.
        let fits = super::get_commit_details(&dir, "HEAD", Some(lines + 20)).unwrap();
        assert_eq!(fits.diff, whole.diff);
        let cut = super::get_commit_details(&dir, "HEAD", Some(10)).unwrap();
        assert_eq!(cut.diff, None, "not kept");
        assert_eq!((cut.stats, cut.author_email), (whole.stats, whole.author_email));

        // A binary file: not described when read ahead, however short.
        std::fs::write(dir.join("data.bin"), [0u8, 1, 2, 0, 255]).unwrap();
        run(&dir, &["add", "data.bin"]);
        commit(&dir, "a.txt", "with a binary file");
        let ahead = super::get_commit_details(&dir, "HEAD", Some(1000)).unwrap();
        assert!(ahead.binaries_pending);
        assert!(ahead.diff.unwrap().contains("Binary files /dev/null and b/data.bin differ"));
        assert_eq!(ahead.stats.files_added, 1);
        let selected = super::get_commit_details(&dir, "HEAD", None).unwrap();
        assert!(!selected.binaries_pending && !whole.binaries_pending);
        assert!(selected.diff.unwrap().contains("Binary file data.bin"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The checked-out branch comes first among a commit's labels, and an
    /// annotated tag is listed on the commit it points at.
    #[test]
    fn ref_labels_cover_branches_and_peeled_tags() {
        use crate::git::models::RefKind;

        let dir = std::env::temp_dir().join(format!("ghh-ref-labels-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = git2::Repository::init(&dir).unwrap();
        let sig = git2::Signature::now("t", "t@t").unwrap();
        let tree_id = repo.index().unwrap().write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        let oid = repo
            .commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])
            .unwrap();
        let commit_obj = repo.find_object(oid, None).unwrap();
        repo.tag("v1", &commit_obj, &sig, "annotated", false)
            .unwrap();

        let labels = super::load_ref_labels(&dir);
        let on_commit = &labels[&oid.to_string()];
        // HEAD branch sorts first, annotated tag peels to the commit.
        assert!(on_commit[0].kind == RefKind::Branch && on_commit[0].is_head);
        assert!(
            on_commit
                .iter()
                .any(|l| l.kind == RefKind::Tag && l.name == "v1")
        );
        // Asked from a folder inside the repository: the same labels.
        let inside = dir.join("a/b");
        std::fs::create_dir_all(&inside).unwrap();
        assert_eq!(super::load_ref_labels(&inside), labels);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `base` – A – B – C with S on `fork_at`, merged on top as M, then D.
    fn with_side_branch(name: &str, fork_at: &str) -> std::path::PathBuf {
        use crate::git::refs::testing::{commit, repo, run};
        let dir = repo(name);
        for subject in ["A", "B", "C"] {
            commit(&dir, &format!("{subject}.txt"), subject);
            run(&dir, &["tag", subject]);
        }
        run(&dir, &["checkout", "-q", "-b", "side", fork_at]);
        commit(&dir, "S.txt", "S");
        run(&dir, &["tag", "S"]);
        run(&dir, &["checkout", "-q", "-"]);
        run(&dir, &["merge", "-q", "--no-ff", "-m", "M", "side"]);
        commit(&dir, "D.txt", "D");
        dir
    }

    fn out(dir: &std::path::Path, args: &[&str]) -> String {
        crate::git::staging::cli(dir, args).unwrap()
    }

    /// What a squash is allowed to fold is decided by the parents: a
    /// parallel branch next to the range used to lose or undo changes.
    #[test]
    fn squash_next_to_a_side_branch_keeps_every_change_or_is_refused() {
        use crate::git::refs::testing::run;
        let id = |dir: &std::path::Path, rev: &str| out(dir, &["rev-parse", rev]).trim().to_string();
        let squash = |dir: &std::path::Path, base: &str, others: &[&str]| {
            let others: Vec<String> = others.iter().map(|rev| id(dir, rev)).collect();
            super::squash_commits(dir, &id(dir, base), &others, "one").map_err(|e| e.to_string())
        };
        let files = |dir: &std::path::Path, rev: &str| out(dir, &["show", "--format=", "--name-only", rev]);

        // The branch starts at A, inside A..C.
        let dir = with_side_branch("squash-fork", "A");
        let before = id(&dir, "HEAD");
        for (base, others, why) in [
            ("A", &["B"][..], "starts a branch inside the selection"),
            ("A", &["B", "C"], "starts a branch inside the selection"),
            ("A", &["S"], "starts a branch inside the selection"),
            ("B", &["S"], "parallel branches"),
            ("A", &["B", "S"], "parallel branches"),
            ("A", &["C"], "(B) lies between selected commits"),
            ("C", &["HEAD~1"], "merge"),
            ("C", &["HEAD"], "(M) lies between selected commits"),
        ] {
            let refused = squash(&dir, base, others).unwrap_err();
            assert!(refused.contains(why), "{base}+{others:?}: {refused}");
            assert_eq!(id(&dir, "HEAD"), before, "nothing moved");
        }
        // Above that point: the side branch is not touched.
        squash(&dir, "B", &["C"]).unwrap();
        assert_eq!(files(&dir, "HEAD~2").split_whitespace().collect::<Vec<_>>(), ["B.txt", "C.txt"]);
        assert_eq!(id(&dir, "HEAD~1^2"), id(&dir, "S"));
        assert_eq!(id(&dir, "HEAD^{tree}"), id(&dir, &format!("{before}^{{tree}}")));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());

        // The branch starts at the newest selected commit: it moves along.
        let dir = with_side_branch("squash-below-fork", "B");
        squash(&dir, "A", &["B"]).unwrap();
        assert_eq!(files(&dir, "HEAD~1^2").trim(), "S.txt");
        assert_eq!(id(&dir, "HEAD~1^2~1"), id(&dir, "HEAD~3"), "both stand on the combined commit");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());

        // A commit of no branch in HEAD.
        let dir = with_side_branch("squash-elsewhere", "B");
        run(&dir, &["reset", "-q", "--hard", "C"]);
        let refused = squash(&dir, "C", &["S"]).unwrap_err();
        assert!(refused.contains('1') && refused.contains('2'), "{refused}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// An edit moves what stands on the commit, and nothing beside it.
    #[test]
    fn an_edit_leaves_a_side_branch_below_it_alone() {
        let dir = with_side_branch("edit-beside", "A");
        let id = |rev: &str| out(&dir, &["rev-parse", rev]).trim().to_string();
        let elsewhere = id("S");
        super::modify_commit(&dir, &id("B"), Some("B, edited"), None, None, None).unwrap();
        assert_eq!(id("HEAD~1^2"), elsewhere);
        assert_eq!(out(&dir, &["log", "--first-parent", "--format=%s", "-5"]).lines().collect::<Vec<_>>(), ["D", "M", "C", "B, edited", "A"]);
        assert!(super::modify_commit(&dir, &id("B"), Some("x"), None, None, None).is_err(), "no longer in the branch");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Regression: an edited date must land on BOTH signatures — the old
    /// code rewrote only the author date, so committer-date-ordered tools
    /// kept showing the old date.
    #[test]
    fn modify_commit_date_updates_committer_date_too() {
        let dir = std::env::temp_dir().join(format!("ghh-mod-date-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = git2::Repository::init(&dir).unwrap();
        let sig = git2::Signature::new("t", "t@t", &git2::Time::new(1_000_000, 0)).unwrap();
        let tree_id = repo.index().unwrap().write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        let oid = repo
            .commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])
            .unwrap();

        super::modify_commit(&dir, &oid.to_string(), None, None, None, Some("2000000")).unwrap();

        let head = repo.head().unwrap().peel_to_commit().unwrap();
        assert_eq!(head.author().when().seconds(), 2_000_000);
        assert_eq!(
            head.committer().when().seconds(),
            2_000_000,
            "committer date must follow the edited date"
        );
        // Without a date edit both signatures keep their own dates.
        super::modify_commit(
            &dir,
            &head.id().to_string(),
            Some("renamed message"),
            None,
            None,
            None,
        )
        .unwrap();
        let head = repo.head().unwrap().peel_to_commit().unwrap();
        assert_eq!(head.committer().when().seconds(), 2_000_000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Regression: `git log -- <path>` history simplification drops merge
    /// commits, so a merge touching the file was invisible to file search
    /// (366029b in big-dummy-repo). --full-history must keep it.
    #[test]
    fn file_search_includes_merge_commits_touching_the_file() {
        let dir = std::env::temp_dir().join(format!("ghh-file-merge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = git2::Repository::init(&dir).unwrap();
        let sig = git2::Signature::now("t", "t@t").unwrap();
        let make_commit = |parents: &[git2::Oid], entries: &[(&str, &str)], msg: &str| {
            let mut builder = repo.treebuilder(None).unwrap();
            for (name, content) in entries {
                let blob = repo.blob(content.as_bytes()).unwrap();
                builder.insert(name, blob, 0o100644).unwrap();
            }
            let tree = repo.find_tree(builder.write().unwrap()).unwrap();
            let parent_commits: Vec<git2::Commit> = parents
                .iter()
                .map(|oid| repo.find_commit(*oid).unwrap())
                .collect();
            let parent_refs: Vec<&git2::Commit> = parent_commits.iter().collect();
            repo.commit(None, &sig, &sig, msg, &tree, &parent_refs)
                .unwrap()
        };
        let base = make_commit(&[], &[("CHANGELOG.md", "v1"), ("other.txt", "x")], "base");
        // Side branch edits CHANGELOG.md; mainline edits other.txt.
        let side = make_commit(
            &[base],
            &[("CHANGELOG.md", "v2"), ("other.txt", "x")],
            "side",
        );
        let main = make_commit(
            &[base],
            &[("CHANGELOG.md", "v1"), ("other.txt", "y")],
            "main",
        );
        // Merge takes the side's CHANGELOG.md: TREESAME to side -> default
        // git log -- CHANGELOG.md drops it.
        let merge = make_commit(
            &[main, side],
            &[("CHANGELOG.md", "v2"), ("other.txt", "y")],
            "merge side",
        );
        // A branch forked before all that, merged after it: the merge has
        // another CHANGELOG.md than that branch, and the one of the main
        // line. It did not change the file.
        let late = make_commit(
            &[base],
            &[("CHANGELOG.md", "v1"), ("other.txt", "x"), ("late.txt", "l")],
            "late",
        );
        let unrelated = make_commit(
            &[merge, late],
            &[("CHANGELOG.md", "v2"), ("other.txt", "y"), ("late.txt", "l")],
            "merge late",
        );
        repo.reference("refs/heads/main", unrelated, true, "test")
            .unwrap();
        let hashes =
            super::matching_commit_hashes_for_file(&dir, &["CHANGELOG.md"], true, None, None).unwrap();
        assert!(
            !hashes.contains(&unrelated.to_string()),
            "a merge that only differs from its side parent did not change the file"
        );
        assert!(!hashes.contains(&late.to_string()));
        assert!(hashes.contains(&base.to_string()));
        assert!(hashes.contains(&side.to_string()));
        assert!(
            hashes.contains(&merge.to_string()),
            "merge touching the file must be found"
        );
        assert!(!hashes.contains(&main.to_string()), "main didn't touch it");
        // The search that runs beside the caller finds the same commits.
        let wait = |search: super::FileSearch| {
            let mut all = std::collections::HashSet::new();
            loop {
                let (found, ended) = search.take();
                all.extend(found);
                match ended {
                    Some(result) => break result.map(|()| all),
                    None => std::thread::sleep(std::time::Duration::from_millis(2)),
                }
            }
        };
        let beside = wait(super::FileSearch::start(&dir, &["CHANGELOG.md"], true, None).unwrap());
        assert_eq!(beside.unwrap(), hashes);
        // What git refuses is an error, not an empty result.
        let refused = wait(super::FileSearch::start(&dir, &[":(nope)x"], true, None).unwrap());
        assert!(refused.is_err());
        // Fast mode documents the tradeoff: the merge is simplified away.
        let fast =
            super::matching_commit_hashes_for_file(&dir, &["CHANGELOG.md"], false, None, None).unwrap();
        assert!(!fast.contains(&merge.to_string()), "fast mode skips merges");
        // A merge view: only what the merge brought in is walked — the
        // side commit and the merge, not the base under both.
        let range = format!("{merge}^1..{merge}");
        let inside =
            super::matching_commit_hashes_for_file(&dir, &["CHANGELOG.md"], true, None, Some(&range))
                .unwrap();
        assert!(inside.contains(&side.to_string()) && inside.contains(&merge.to_string()));
        assert!(!inside.contains(&base.to_string()), "outside the merge");
        // A range git cannot resolve is an error the caller falls back from.
        assert!(
            super::matching_commit_hashes_for_file(&dir, &["x"], true, None, Some("nope^1..nope"))
                .is_err()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// --diff-filter narrows file search to one action: add/modify/delete.
    #[test]
    fn file_search_diff_filter_narrows_by_action() {
        let dir = std::env::temp_dir().join(format!("ghh-file-action-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = git2::Repository::init(&dir).unwrap();
        let sig = git2::Signature::now("t", "t@t").unwrap();
        let make_commit = |parents: &[git2::Oid], entries: &[(&str, &str)], msg: &str| {
            let mut builder = repo.treebuilder(None).unwrap();
            for (name, content) in entries {
                let blob = repo.blob(content.as_bytes()).unwrap();
                builder.insert(name, blob, 0o100644).unwrap();
            }
            let tree = repo.find_tree(builder.write().unwrap()).unwrap();
            let parent_commits: Vec<git2::Commit> = parents
                .iter()
                .map(|oid| repo.find_commit(*oid).unwrap())
                .collect();
            let parent_refs: Vec<&git2::Commit> = parent_commits.iter().collect();
            repo.commit(None, &sig, &sig, msg, &tree, &parent_refs)
                .unwrap()
        };
        let added = make_commit(&[], &[("file.txt", "v1"), ("keep.txt", "k")], "add file");
        let modified = make_commit(
            &[added],
            &[("file.txt", "v2"), ("keep.txt", "k")],
            "modify file",
        );
        let deleted = make_commit(&[modified], &[("keep.txt", "k")], "delete file");
        repo.reference("refs/heads/main", deleted, true, "test")
            .unwrap();
        let by = |filter: Option<char>| {
            super::matching_commit_hashes_for_file(&dir, &["file.txt"], true, filter, None).unwrap()
        };
        let all = by(None);
        assert!(all.contains(&added.to_string()));
        assert!(all.contains(&modified.to_string()));
        assert!(all.contains(&deleted.to_string()));
        assert_eq!(by(Some('A')), [added.to_string()].into_iter().collect());
        assert_eq!(by(Some('M')), [modified.to_string()].into_iter().collect());
        assert_eq!(by(Some('D')), [deleted.to_string()].into_iter().collect());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_sort_is_topological_like_gitk() {
        // gitk passes no ordering flag and reorders git log itself; the result
        // matches --topo-order, so that is the default here.
        assert_eq!(CommitSort::default(), CommitSort::Topo);
        assert_eq!(CommitSort::Topo.libgit2_sorting(), Sort::TOPOLOGICAL);
        assert_eq!(
            CommitSort::Date.libgit2_sorting(),
            Sort::TOPOLOGICAL | Sort::TIME
        );
    }

    /// Entered wall-clock time is interpreted in the commit's timezone, so
    /// display → edit → parse round-trips to the same timestamp.
    #[test]
    fn parse_date_uses_commit_offset_not_utc() {
        // 2020-12-25 18:31 at UTC+03:00 = 15:31 UTC = 1608910260
        let t = parse_date_to_git_time("2020-12-25 18:31", 180, 0).unwrap();
        assert_eq!(t.seconds(), 1608910260);
        assert_eq!(t.offset_minutes(), 180);

        // Round-trip through the display formatter.
        let info = commit("a", "one");
        let info = crate::git::CommitInfo {
            timestamp: t.seconds(),
            offset_minutes: t.offset_minutes(),
            ..info
        };
        assert_eq!(info.date_display_text(), "2020-12-25 18:31");
        assert_eq!(info.date_edit_text(), "2020-12-25 18:31:00");

        // Negative offset and date-only form: midnight at UTC-05:30.
        let t = parse_date_to_git_time("2020-12-25", -330, 0).unwrap();
        assert_eq!(t.seconds(), 1608854400 + 330 * 60);

        // Raw unix timestamp passes through untouched.
        assert_eq!(
            parse_date_to_git_time("1608910260", 180, 0)
                .unwrap()
                .seconds(),
            1608910260
        );
    }

    /// Inputs without an explicit seconds part get the wall clock's current
    /// seconds — edited commits must not all land on :00.
    #[test]
    fn parse_date_fills_missing_seconds() {
        let base = parse_date_to_git_time("2020-12-25 18:31", 180, 0)
            .unwrap()
            .seconds();
        // HH:MM input: fill applied.
        assert_eq!(
            parse_date_to_git_time("2020-12-25 18:31", 180, 42)
                .unwrap()
                .seconds(),
            base + 42
        );
        // Explicit seconds win — no fill.
        assert_eq!(
            parse_date_to_git_time("2020-12-25 18:31:07", 180, 42)
                .unwrap()
                .seconds(),
            base + 7
        );
        // Date-only input: midnight + fill.
        let midnight = parse_date_to_git_time("2020-12-25", 0, 0)
            .unwrap()
            .seconds();
        assert_eq!(
            parse_date_to_git_time("2020-12-25", 0, 59)
                .unwrap()
                .seconds(),
            midnight + 59
        );
        // Out-of-range fill is clamped, never rolls the minute over.
        assert_eq!(
            parse_date_to_git_time("2020-12-25 18:31", 180, 99)
                .unwrap()
                .seconds(),
            base + 59
        );
    }

    #[test]
    fn sort_toggles_both_ways() {
        assert_eq!(CommitSort::Topo.toggled(), CommitSort::Date);
        assert_eq!(CommitSort::Date.toggled(), CommitSort::Topo);
        assert_eq!(CommitSort::Topo.toggled().toggled(), CommitSort::Topo);
    }

    /// A list row with only hash and subject set.
    fn commit(hash: &str, message: &str) -> crate::git::CommitInfo {
        crate::git::CommitInfo {
            hash: hash.to_string(),
            message: message.to_string(),
            full_message: None,
            author_name: "Author".to_string(),
            author_email: String::new(),
            timestamp: 1,
            offset_minutes: 0,
            parent_indices: None,
            is_merge: false,
            graph_prefix: String::new(),
            graph_prefix_lanes: Vec::new(),
        }
    }

    /// A longer list with the same start is a stable prefix; the same
    /// commits in another order are not.
    #[test]
    fn progressive_batches_require_stable_prefix() {
        let first = vec![commit("a", "one"), commit("b", "two")];
        let extended = vec![commit("a", "one"), commit("b", "two"), commit("c", "three")];
        let reordered = vec![commit("b", "two"), commit("a", "one"), commit("c", "three")];

        assert!(has_stable_commit_prefix(&first, &extended));
        assert!(!has_stable_commit_prefix(&first, &reordered));
    }

    /// A/M/D/R detection for the file-search letters, against a real repo:
    /// add → modify → rename → delete of the same file.
    #[test]
    fn file_status_detects_a_m_r_d() {
        let dir = std::env::temp_dir().join(format!("ghh-fstatus-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = git2::Repository::init(&dir).unwrap();
        let sig = git2::Signature::now("t", "t@t").unwrap();
        let commit_all = |message: &str| {
            let mut index = repo.index().unwrap();
            index
                .add_all(["."], git2::IndexAddOption::DEFAULT, None)
                .unwrap();
            index.update_all(["."], None).unwrap();
            index.write().unwrap();
            let tree_id = index.write_tree().unwrap();
            let tree = repo.find_tree(tree_id).unwrap();
            let parent = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
            let parents: Vec<&git2::Commit> = parent.iter().collect();
            repo.commit(Some("HEAD"), &sig, &sig, message, &tree, &parents)
                .unwrap()
                .to_string()
        };

        std::fs::write(dir.join("data.txt"), "one\ntwo\nthree\n").unwrap();
        let added = commit_all("add");
        std::fs::write(dir.join("data.txt"), "one\ntwo\nthree\nfour\n").unwrap();
        let modified = commit_all("modify");
        std::fs::rename(dir.join("data.txt"), dir.join("moved.txt")).unwrap();
        let renamed = commit_all("rename");
        std::fs::remove_file(dir.join("moved.txt")).unwrap();
        let deleted = commit_all("delete");

        let patterns = vec!["data.txt".to_string(), "moved.txt".to_string()];
        let status = |hash: &str| super::file_status_in_commit(&dir, hash, &patterns).unwrap();
        assert_eq!(status(&added), Some('A'));
        assert_eq!(status(&modified), Some('M'));
        assert_eq!(status(&renamed), Some('R'));
        assert_eq!(status(&deleted), Some('D'));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A name without a folder is found anywhere in the tree and case
    /// does not count; git's search, the letter of the row and the pick
    /// in the Files column read a pattern the same way.
    #[test]
    fn a_file_pattern_finds_the_same_for_git_the_letter_and_the_files_column() {
        let dir = std::env::temp_dir().join(format!("ghh-file-patterns-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}");
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        run(&["init", "-q"]);
        // One commit per file: a pattern is told by the commits it finds.
        let paths = [
            "README.md",
            "docs/DEVELOPMENT.md",
            "docs/README.md",
            "crates/app/docs/notes.txt",
            "crates/app/src/main.rs",
            "mydocs/x.txt",
        ];
        let mut hash_of = std::collections::HashMap::new();
        for path in paths {
            let file = dir.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, path).unwrap();
            run(&["add", "-A"]);
            run(&["commit", "-q", "-m", path]);
            hash_of.insert(path, run(&["rev-parse", "HEAD"]));
        }
        let cases: [(&str, &[&str]); 13] = [
            ("Development.md", &["docs/DEVELOPMENT.md"]),
            ("readme.md", &["README.md", "docs/README.md"]),
            ("/readme.md", &["README.md"]),
            ("docs", &["docs/DEVELOPMENT.md", "docs/README.md", "crates/app/docs/notes.txt"]),
            ("/docs", &["docs/DEVELOPMENT.md", "docs/README.md"]),
            ("DOCS/readme.md", &["docs/README.md"]),
            ("docs/notes.txt", &["crates/app/docs/notes.txt"]),
            ("app/docs", &["crates/app/docs/notes.txt"]),
            ("/app/docs", &[]),
            ("/crates/app", &["crates/app/docs/notes.txt", "crates/app/src/main.rs"]),
            ("*.RS", &["crates/app/src/main.rs"]),
            ("note?.txt", &["crates/app/docs/notes.txt"]),
            ("nothing", &[]),
        ];
        for (pattern, expected) in cases {
            let found =
                super::matching_commit_hashes_for_file(&dir, &[pattern], true, None, None).unwrap();
            let patterns = vec![pattern.to_string()];
            for path in paths {
                let wanted = expected.contains(&path);
                assert_eq!(found.contains(&hash_of[path]), wanted, "git: {pattern} on {path}");
                assert_eq!(
                    super::file_status_in_commit(&dir, &hash_of[path], &patterns).unwrap(),
                    wanted.then_some('A'),
                    "letter: {pattern} on {path}"
                );
                assert_eq!(
                    super::first_matching_path(&patterns, [path]).is_some(),
                    wanted,
                    "files column: {pattern} on {path}"
                );
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Unborn HEAD (fresh `git init`): loader completes with zero commits
    /// instead of erroring or hanging.
    #[test]
    fn loader_handles_unborn_head() {
        let dir = std::env::temp_dir().join(format!("ghh-unborn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        git2::Repository::init(&dir).unwrap();

        let mut emitted = Vec::new();
        super::load_commits_progressive(&dir, CommitSort::Topo, &[2], |commits, complete, _| {
            emitted.push((commits.len(), complete));
            true
        })
        .unwrap();
        assert_eq!(emitted, vec![(0, true)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Not a repository at all: loader errors instead of hanging or panicking.
    #[test]
    fn loader_errors_on_non_repo() {
        let dir = std::env::temp_dir().join(format!("ghh-non-repo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let result = super::load_commits_progressive(&dir, CommitSort::Topo, &[2], |_, _, _| true);
        assert!(result.is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// End-to-end: libgit2 progressive loader emits stable-prefix batches with
    /// parent indices resolved and metadata populated.
    #[test]
    fn libgit2_progressive_loader_resolves_parents_and_batches() {
        let dir = std::env::temp_dir().join(format!("ghh-libgit2-loader-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = git2::Repository::init(&dir).unwrap();
        let sig = git2::Signature::now("Loader Test", "l@t").unwrap();
        let tree_id = repo.index().unwrap().write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        let mut parent: Option<git2::Oid> = None;
        for i in 0..5 {
            let parents: Vec<git2::Commit> = parent
                .map(|p| repo.find_commit(p).unwrap())
                .into_iter()
                .collect();
            let parent_refs: Vec<&git2::Commit> = parents.iter().collect();
            parent = Some(
                repo.commit(
                    Some("HEAD"),
                    &sig,
                    &sig,
                    &format!("c{i}"),
                    &tree,
                    &parent_refs,
                )
                .unwrap(),
            );
        }

        let mut batches: Vec<(usize, bool)> = Vec::new();
        let mut prev: Vec<crate::git::CommitInfo> = Vec::new();
        super::load_commits_progressive(&dir, CommitSort::Topo, &[2], |commits, complete, _| {
            assert!(has_stable_commit_prefix(&prev, &commits));
            batches.push((commits.len(), complete));
            prev = commits;
            true
        })
        .unwrap();

        assert_eq!(batches, vec![(2, false), (5, true)]);
        let full = prev;
        assert_eq!(full[0].message, "c4"); // newest first
        assert_eq!(full[0].author_name, "Loader Test");
        assert_eq!(full[0].parent_indices, Some(vec![1])); // parents resolved in-walk
        assert_eq!(full[4].parent_indices, Some(vec![])); // root
        assert!(!full[0].is_merge);
        assert_eq!(full[0].hash.len(), 40);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod perf_probe {
    //! Stage-cost benches, run explicitly (never in normal `cargo test`):
    //!   just bench          — synthetic fixtures, machine-independent
    //!   just bench-repo     — stages against the big test repo (if present)
    use std::time::Instant;

    /// A large local repository; the test is skipped where it is missing.
    const BIG_REPO: &str = "/home/arunas/dev/ariva/repos/big-dummy-repo";

    fn synthetic_commits(len: usize) -> Vec<crate::git::CommitInfo> {
        // Linear chain with a merge every 10th commit back 5 — enough lane
        // churn to exercise both engines' hot paths.
        (0..len)
            .map(|i| {
                let mut parents = if i + 1 < len { vec![i + 1] } else { vec![] };
                if i % 10 == 0 && i + 5 < len {
                    parents.push(i + 5);
                }
                let mut c = crate::git::CommitInfo::placeholder();
                c.hash = format!("{i:040x}");
                c.message = format!("commit {i} touching things");
                c.author_name = "Bench Author".into();
                c.is_merge = parents.len() > 1;
                c.parent_indices = Some(parents);
                c
            })
            .collect()
    }

    /// Engine + search throughput on 100k synthetic commits. Prints timings;
    /// fails only if wildly off the rails (10x the expected ceilings), so CI
    /// noise doesn't cause flakes but a real regression still screams.
    #[test]
    #[ignore]
    fn bench_engines_and_search_synthetic() {
        let mut commits = synthetic_commits(100_000);
        let end = commits.len();

        let t = Instant::now();
        let layout = crate::git::tree_layout::TreeLayout::build(&commits);
        let layout_ms = t.elapsed().as_millis();

        let t = Instant::now();
        let mut lanes = crate::git::tree_layout::TreeLaneEngine::new();
        lanes.extend(&mut commits, &layout, end);
        let tree_ms = t.elapsed().as_millis();

        let t = Instant::now();
        let mut columns = Vec::new();
        crate::git::graph::extend_graph_prefixes(&mut commits, 0, end, &mut columns);
        let classic_ms = t.elapsed().as_millis();

        let t = Instant::now();
        let hits = commits
            .iter()
            .filter(|c| crate::app::features::search::wildcard_or_contains(&c.message, "touching"))
            .count();
        let search_ms = t.elapsed().as_millis();

        println!(
            "bench 100k: layout={layout_ms}ms tree={tree_ms}ms classic={classic_ms}ms search={search_ms}ms ({hits} hits)"
        );
        assert!(
            layout_ms < 2_000,
            "TreeLayout::build regressed: {layout_ms}ms"
        );
        assert!(tree_ms < 2_000, "tree lanes regressed: {tree_ms}ms");
        assert!(
            classic_ms < 3_000,
            "classic lanes regressed: {classic_ms}ms"
        );
        assert!(search_ms < 1_000, "search scan regressed: {search_ms}ms");
        assert_eq!(hits, 100_000);
    }

    /// Real-repo stage costs; skipped when the big test repo is absent.
    #[test]
    #[ignore]
    fn perf_big_repo_stages() {
        let repo = std::path::Path::new(BIG_REPO);
        if !repo.is_dir() {
            eprintln!("skip: {BIG_REPO} not present");
            return;
        }
        let t = Instant::now();
        let mut commits = super::load_commits(repo, super::CommitSort::Topo).unwrap();
        println!(
            "load_commits (hybrid walk): {:?} for {} commits",
            t.elapsed(),
            commits.len()
        );

        let t = Instant::now();
        let layout = crate::git::tree_layout::TreeLayout::build(&commits);
        println!("TreeLayout::build: {:?}", t.elapsed());

        let t = Instant::now();
        let mut lanes = crate::git::tree_layout::TreeLaneEngine::new();
        let end = commits.len();
        lanes.extend(&mut commits, &layout, end);
        println!("TreeLaneEngine::extend full: {:?}", t.elapsed());

        let t = Instant::now();
        let mut columns = Vec::new();
        crate::git::graph::extend_graph_prefixes(&mut commits, 0, end, &mut columns);
        println!("classic extend full: {:?}", t.elapsed());
    }
}

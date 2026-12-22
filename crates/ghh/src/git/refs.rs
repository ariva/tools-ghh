//! Branches and tags as a list (`for-each-ref`), with what the Refs screen
//! shows about each: last update, author, subject, upstream, merged into
//! the main branch or not, and the last commits of a ref. The second half
//! ("Changing refs") holds the local actions on them: switch, create,
//! rename, delete, move the checked-out branch, and the snapshots and
//! hidden refs the undo list needs. Nothing here talks to a remote
//! (`remote.rs` does).

use super::{Error, Result};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

/// Which of the three lists of the Refs screen a ref belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefGroup {
    /// `refs/heads/…`
    Local,
    /// `refs/remotes/…` (without `origin/HEAD`).
    Remote,
    /// `refs/tags/…`
    Tag,
}

/// One branch or tag, with everything the Refs screen shows on its row.
#[derive(Debug, Clone, PartialEq)]
pub struct RefEntry {
    pub group: RefGroup,
    /// `main`, `origin/main`, `v1.0`.
    pub name: String,
    /// `refs/heads/main` — the stable identity.
    pub full_name: String,
    /// Commit the ref leads to (an annotated tag peeled to its commit).
    pub hash: String,
    /// Committer date of that commit, or the tagger date of an annotated
    /// tag: seconds since the epoch, for sorting.
    pub updated: i64,
    /// The same moment, `2026-11-25 23:29` in local time.
    pub updated_text: String,
    /// Commit author, or the tagger of an annotated tag.
    pub author: String,
    /// First line of the commit message (of the tag message when annotated).
    pub subject: String,
    /// `origin/main` — the branch this local branch tracks.
    pub upstream: Option<String>,
    /// To push / to pull against the upstream; `None` without one.
    pub upstream_ahead_behind: Option<(usize, usize)>,
    /// The upstream is configured but no longer exists on the remote.
    pub upstream_gone: bool,
    /// The checked-out branch.
    pub is_head: bool,
    /// Annotated tag (has its own message and tagger).
    pub annotated: bool,
    /// Another worktree has this branch checked out, at this path: git
    /// refuses to switch to it or delete it here.
    pub worktree: Option<String>,
}

/// How a ref stands against the main branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MergeInfo {
    /// Commits only on the ref; `None` when git is too old to count them.
    pub ahead: Option<usize>,
    /// Commits only on the main branch; `None` like `ahead`.
    pub behind: Option<usize>,
    /// Everything on the ref is in the main branch.
    pub merged: bool,
}

/// One line of the preview pane.
#[derive(Debug, Clone, PartialEq)]
pub struct RefLogLine {
    /// The full hash: what an action on the commit (a cherry-pick) names.
    pub hash: String,
    pub short_hash: String,
    /// Committer date, `2026-11-25 23:29` in local time.
    pub date: String,
    pub author: String,
    pub subject: String,
    /// Not in the main branch: the ref's own work.
    pub only_here: bool,
}

/// How git writes the dates shown here: to the minute, in local time.
const DATE_FORMAT: &str = "format-local:%Y-%m-%d %H:%M";
/// Between the fields of one record; cannot occur in a ref name, and a
/// subject or author holding it would only be cut short.
const FIELD: char = '\u{1f}';

/// Run `git -C <repo> <args>` and give back what it printed. When git
/// fails, the error holds what it said on stderr: callers show that text.
pub(super) fn git(repo_path: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(args)
        .output()?;
    if !output.status.success() {
        return Err(Error::Cli(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }
    Ok(String::from_utf8(output.stdout)?)
}

/// Every local branch, remote branch and tag, in git's (name) order.
pub fn list_refs(repo_path: &Path) -> Result<Vec<RefEntry>> {
    // `*` fields are those of the commit an annotated tag points at; they
    // are empty for branches and lightweight tags.
    let format = [
        "%(refname)",
        // Not `:short`: git writes that as `tags/v1` and `heads/v1` when
        // a tag and a branch share the name, and no action knows the ref
        // by such a name. The same for the upstream below.
        "%(refname:lstrip=2)",
        "%(objecttype)",
        "%(objectname)",
        "%(*objectname)",
        "%(creatordate:unix)",
        &format!("%(creatordate:{DATE_FORMAT})"),
        "%(authorname)",
        "%(taggername)",
        "%(subject)",
        "%(upstream:lstrip=2)",
        "%(upstream:track,nobracket)",
        "%(HEAD)",
        "%(worktreepath)",
    ]
    .join("%1f");
    let out = git(
        repo_path,
        &[
            "for-each-ref",
            &format!("--format={format}"),
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ],
    )?;
    Ok(out.lines().filter_map(parse_ref_line).collect())
}

/// One line of the `for-each-ref` output of `list_refs` as an entry.
/// `None` for a line that does not have every field, and for
/// `origin/HEAD`.
fn parse_ref_line(line: &str) -> Option<RefEntry> {
    let fields: Vec<&str> = line.split(FIELD).collect();
    // The same order as the format in `list_refs`.
    let [
        full_name,
        name,
        object_type,
        object,
        peeled,
        updated,
        updated_text,
        author,
        tagger,
        subject,
        upstream,
        track,
        head,
        worktree,
    ] = fields[..]
    else {
        return None;
    };
    let group = if full_name.starts_with("refs/heads/") {
        RefGroup::Local
    } else if full_name.starts_with("refs/remotes/") {
        // `origin/HEAD` only says which branch the remote calls its main.
        if full_name.ends_with("/HEAD") {
            return None;
        }
        RefGroup::Remote
    } else {
        RefGroup::Tag
    };
    // Only an annotated tag is an object of its own; every other ref
    // points straight at a commit.
    let annotated = object_type == "tag";
    Some(RefEntry {
        group,
        name: name.to_string(),
        full_name: full_name.to_string(),
        hash: if annotated { peeled } else { object }.to_string(),
        updated: updated.parse().unwrap_or(0),
        updated_text: updated_text.to_string(),
        author: if annotated { tagger } else { author }.to_string(),
        subject: subject.to_string(),
        upstream: (!upstream.is_empty()).then(|| upstream.to_string()),
        upstream_ahead_behind: (!upstream.is_empty() && track != "gone")
            .then(|| parse_track(track)),
        upstream_gone: track == "gone",
        is_head: head == "*",
        annotated,
        // The checked-out branch names this worktree; that is not news.
        worktree: (!worktree.is_empty() && head != "*").then(|| worktree.to_string()),
    })
}

/// `ahead 2, behind 1` / `ahead 2` / `behind 1` / `` (in step).
fn parse_track(track: &str) -> (usize, usize) {
    let count = |word: &str| {
        track
            .split(", ")
            .find_map(|part| part.strip_prefix(word))
            .and_then(|number| number.trim().parse().ok())
            .unwrap_or(0)
    };
    (count("ahead"), count("behind"))
}

/// The branch "merged" is measured against: the setting when it names a
/// ref that exists, else what the remote calls its main branch, else
/// `main`, else `master`. A full ref name.
pub fn main_branch(repo_path: &Path, setting: Option<&str>) -> Option<String> {
    let exists = |full: &str| git(repo_path, &["rev-parse", "--verify", "--quiet", full]).is_ok();
    // A short name as a full one: the local branch first, then the
    // remote-tracking one (`origin/main`).
    let resolve = |short: &str| {
        [
            format!("refs/heads/{short}"),
            format!("refs/remotes/{short}"),
        ]
        .into_iter()
        .find(|full| exists(full))
    };
    if let Some(found) = setting.and_then(resolve) {
        return Some(found);
    }
    // refs/remotes/origin/main -> prefer the local branch of that name.
    if let Ok(remote_head) = git(
        repo_path,
        &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"],
    ) {
        let remote_head = remote_head.trim();
        let local = remote_head
            .strip_prefix("refs/remotes/origin/")
            .and_then(resolve);
        if let Some(found) = local.or_else(|| exists(remote_head).then(|| remote_head.to_string()))
        {
            return Some(found);
        }
    }
    ["main", "master"].into_iter().find_map(resolve)
}

/// How each ref under `prefixes` stands against `base`. Counts need git
/// 2.41 (`%(ahead-behind)`); an older git still says merged or not.
pub fn merge_info(
    repo_path: &Path,
    base: &str,
    prefixes: &[&str],
) -> Result<HashMap<String, MergeInfo>> {
    match merge_info_counted(repo_path, base, prefixes) {
        Ok(info) => Ok(info),
        // An older git does not know `%(ahead-behind)` and fails.
        Err(_) => merge_info_plain(repo_path, base, prefixes),
    }
}

/// With the counts, in one `for-each-ref` call. A ref with nothing of its
/// own (ahead 0) is merged. Fails on a git older than 2.41.
fn merge_info_counted(
    repo_path: &Path,
    base: &str,
    prefixes: &[&str],
) -> Result<HashMap<String, MergeInfo>> {
    let format = format!("--format=%(refname)%1f%(ahead-behind:{base})");
    let mut args = vec!["for-each-ref", format.as_str()];
    args.extend(prefixes);
    let out = git(repo_path, &args)?;
    Ok(out
        .lines()
        .filter_map(|line| {
            let (name, counts) = line.split_once(FIELD)?;
            let (ahead, behind) = counts.split_once(' ')?;
            let ahead: usize = ahead.parse().ok()?;
            Some((
                name.to_string(),
                MergeInfo {
                    ahead: Some(ahead),
                    behind: behind.parse().ok(),
                    merged: ahead == 0,
                },
            ))
        })
        .collect())
}

/// Without the counts, for an older git: every ref under `prefixes`,
/// merged when `for-each-ref --merged <base>` lists it too.
pub(crate) fn merge_info_plain(
    repo_path: &Path,
    base: &str,
    prefixes: &[&str],
) -> Result<HashMap<String, MergeInfo>> {
    // The refs under `prefixes`: all of them, or only those merged into
    // the given base.
    let list = |merged: Option<&str>| -> Result<HashSet<String>> {
        let mut args = vec!["for-each-ref", "--format=%(refname)"];
        if let Some(base) = merged {
            args.extend(["--merged", base]);
        }
        args.extend(prefixes);
        Ok(git(repo_path, &args)?.lines().map(String::from).collect())
    };
    let merged = list(Some(base))?;
    Ok(list(None)?
        .into_iter()
        .map(|name| {
            let info = MergeInfo {
                ahead: None,
                behind: None,
                merged: merged.contains(&name),
            };
            (name, info)
        })
        .collect())
}

/// Does a commit match the filter of the commits pane? Every word of
/// `words` (lower case) must be in the subject or the author, whatever
/// their case, or be the start of the hash.
fn log_line_matches(words: &[String], hash: &str, author: &str, subject: &str) -> bool {
    let (author, subject) = (author.to_lowercase(), subject.to_lowercase());
    (words.iter())
        .all(|word| subject.contains(word) || author.contains(word) || hash.starts_with(word))
}

/// The records of the commits of `full_name`, newest first, at most
/// `limit`. Without words: the newest ones. With words: the whole history
/// is read as git writes it and only matching commits are kept; the
/// reading ends at `limit` matches, or when `stop` is set (the result is
/// not wanted any more).
fn log_records(
    repo_path: &Path,
    full_name: &str,
    limit: usize,
    words: &[String],
    stop: &AtomicBool,
) -> Result<Vec<String>> {
    let date = format!("--date={DATE_FORMAT}");
    let format = "--format=%H%x1f%h%x1f%cd%x1f%an%x1f%s";
    if words.is_empty() {
        let out = git(
            repo_path,
            &["log", "-n", &limit.to_string(), &date, format, full_name, "--"],
        )?;
        return Ok(out.lines().map(String::from).collect());
    }
    let mut child = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["log", &date, format, full_name, "--"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut found = Vec::new();
    if let Some(out) = child.stdout.take() {
        // Bytes, not `lines()`: a subject that is not UTF-8 must not end
        // the reading.
        for record in BufReader::new(out).split(b'\n') {
            if stop.load(Ordering::Relaxed) || found.len() >= limit {
                break;
            }
            let record = String::from_utf8_lossy(&record?).into_owned();
            let mut fields = record.split(FIELD);
            let (hash, author, subject) = (fields.next(), fields.nth(2), fields.next());
            if let (Some(hash), Some(author), Some(subject)) = (hash, author, subject)
                && log_line_matches(words, hash, author, subject)
            {
                found.push(record);
            }
        }
    }
    // Enough was read: git is not left writing into a closed pipe.
    let _ = child.kill();
    let _ = child.wait();
    Ok(found)
}

/// The commits of `full_name` for the commits pane, newest first, at most
/// `limit`, those missing from `base` marked. `filter`: only commits that
/// match all its words (subject, author, start of the hash), looked for in
/// the whole history; empty: the newest commits. `stop` ends a filtered
/// reading early.
pub fn ref_log(
    repo_path: &Path,
    full_name: &str,
    base: Option<&str>,
    limit: usize,
    filter: &str,
    stop: &AtomicBool,
) -> Result<Vec<RefLogLine>> {
    let words: Vec<String> = filter.split_whitespace().map(str::to_lowercase).collect();
    let limit_text = limit.to_string();
    // Hashes on the ref and not on the base. The base itself, or no base
    // at all, marks nothing. Without a filter the same limit is enough:
    // the log shows no more lines than that. A match of a filter can be
    // anywhere in the history, so all of them are read.
    let only_here: HashSet<String> = match base {
        Some(base) if base != full_name => {
            let range = format!("{base}..{full_name}");
            let mut args = vec!["rev-list"];
            if words.is_empty() {
                args.extend(["-n", &limit_text]);
            }
            args.extend([range.as_str(), "--"]);
            git(repo_path, &args)?.lines().map(String::from).collect()
        }
        _ => HashSet::new(),
    };
    Ok(log_records(repo_path, full_name, limit, &words, stop)?
        .iter()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split(FIELD).collect();
            let [hash, short_hash, date, author, subject] = fields[..] else {
                return None;
            };
            Some(RefLogLine {
                hash: hash.to_string(),
                short_hash: short_hash.to_string(),
                date: date.to_string(),
                author: author.to_string(),
                subject: subject.to_string(),
                only_here: only_here.contains(hash),
            })
        })
        .collect())
}

/// Branch names in the order they were last checked out, newest first,
/// from the reflog (`checkout: moving from A to B`). The first is the
/// current branch, the second the one `git switch -` goes back to.
/// Empty when the reflog cannot be read. A checkout of a commit or a tag
/// leaves its name in the list as well: the callers match the names
/// against the branches they have.
pub fn checkout_history(repo_path: &Path) -> Vec<String> {
    // Only the last 1000 moves of HEAD are read.
    let Ok(out) = git(
        repo_path,
        &["reflog", "show", "HEAD", "-n", "1000", "--format=%gs"],
    ) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut names = Vec::new();
    for line in out.lines() {
        let Some((from, to)) = line
            .strip_prefix("checkout: moving from ")
            .and_then(|rest| rest.split_once(" to "))
        else {
            continue;
        };
        // `to` before `from`: the branch moved to was checked out later.
        // Each name is kept once, where it was seen first (its newest).
        for name in [to, from] {
            if seen.insert(name.to_string()) {
                names.push(name.to_string());
            }
        }
    }
    names
}

// ── Changing refs ────────────────────────────────────────────────────────────
//
// Everything below goes through the `git` command: a switch has to respect
// hooks, worktrees and git's refusal to overwrite local changes, and the
// caller shows git's own message when it refuses.

/// "rebase", "merge", … when one is in progress: refs must not be switched
/// or deleted under it.
pub fn operation_in_progress(repo_path: &Path) -> Option<&'static str> {
    use git2::RepositoryState as State;
    let repo = git2::Repository::discover(repo_path).ok()?;
    Some(match repo.state() {
        State::Clean => return None,
        State::Merge => "merge",
        State::Revert | State::RevertSequence => "revert",
        State::CherryPick | State::CherryPickSequence => "cherry-pick",
        State::Bisect => "bisect",
        // What is left are the rebase states and applying a mailbox.
        _ => "rebase",
    })
}

/// Commit `name` (a ref or a hash) leads to right now; `None` when it does
/// not exist. Read before every action so a stale list never acts.
pub fn ref_hash(repo_path: &Path, name: &str) -> Option<String> {
    git(
        repo_path,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{name}^{{commit}}"),
        ],
    )
    .ok()
    .map(|hash| hash.trim().to_string())
    .filter(|hash| !hash.is_empty())
}

/// `7c1d2aa "search: tabs" (Ned Flanders)` for a ref, a commit or a tag
/// object; `None` when it is gone.
pub fn commit_summary(repo_path: &Path, rev: &str) -> Option<String> {
    let out = git(
        repo_path,
        &[
            "log",
            "-1",
            "--format=%h%x1f%s%x1f%an",
            &format!("{rev}^{{commit}}"),
            "--",
        ],
    )
    .ok()?;
    let fields: Vec<&str> = out.trim_end().split(FIELD).collect();
    let [hash, subject, author] = fields[..] else {
        return None;
    };
    Some(format!("{hash} \"{subject}\" ({author})"))
}

/// The checked-out branch; `None` on a detached HEAD.
pub fn current_branch(repo_path: &Path) -> Option<String> {
    git(repo_path, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .ok()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
}

/// `ancestor` is `descendant` or lies under it in the history. Also
/// false when one of the two does not exist.
pub fn is_ancestor(repo_path: &Path, ancestor: &str, descendant: &str) -> bool {
    git(repo_path, &["merge-base", "--is-ancestor", ancestor, descendant]).is_ok()
}

/// The two have a commit in common: without one git merges only when told
/// to, and a rebase copies everything.
pub fn have_common_commit(repo_path: &Path, ours: &str, theirs: &str) -> bool {
    git(repo_path, &["merge-base", ours, theirs]).is_ok()
}

/// `main` of `refs/heads/main`, `origin/main` of a remote branch.
pub fn short_ref_name(full: &str) -> &str {
    (["refs/heads/", "refs/remotes/", "refs/tags/"].iter())
        .find_map(|prefix| full.strip_prefix(prefix))
        .unwrap_or(full)
}

/// How many commits `rev_list` arguments name (`["a..b"]`, `["x", "--not", "--remotes=origin"]`).
/// 0 when git fails (a revision that does not exist).
pub fn count_commits(repo_path: &Path, rev_list: &[&str]) -> usize {
    let mut args = vec!["rev-list", "--count"];
    args.extend(rev_list);
    git(repo_path, &args)
        .ok()
        .and_then(|count| count.trim().parse().ok())
        .unwrap_or(0)
}

/// What `branch` is configured to track: `(remote, branch on it)`. Read
/// from the configuration, not from the refs, so a branch whose upstream
/// was deleted on the remote still says what it tracked. `None`: it
/// tracks nothing, or a local branch.
pub fn tracked_branch(repo_path: &Path, branch: &str) -> Option<(String, String)> {
    let config = |key: &str| {
        git(repo_path, &["config", "--get", &format!("branch.{branch}.{key}")])
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };
    // Remote `.` is how git writes "tracks a local branch".
    let remote = config("remote").filter(|remote| remote != ".")?;
    let merge = config("merge")?;
    Some((remote, merge.strip_prefix("refs/heads/")?.to_string()))
}

/// Commits only in `ours` and only in `theirs`: `(ahead, behind)`.
/// `None` when one of the two does not exist.
pub fn ahead_behind(repo_path: &Path, ours: &str, theirs: &str) -> Option<(usize, usize)> {
    let out = git(
        repo_path,
        &["rev-list", "--left-right", "--count", &format!("{ours}...{theirs}")],
    )
    .ok()?;
    let mut counts = out.split_whitespace().map(|n| n.parse().ok());
    Some((counts.next()??, counts.next()??))
}

/// Paths that differ between two commits. A rename counts as two paths
/// (the old and the new one). Empty when git fails.
pub fn files_between(repo_path: &Path, from: &str, to: &str) -> Vec<String> {
    git(repo_path, &["-c", "core.quotePath=false", "diff", "--name-only", "--no-renames", from, to])
        .map(|out| out.lines().map(String::from).collect())
        .unwrap_or_default()
}

/// Move the checked-out branch forward to `to`, which must contain it.
/// Uncommitted changes in files the move does not touch are carried
/// along; when it would touch one, git refuses and nothing has changed.
pub fn fast_forward(repo_path: &Path, to: &str) -> Result<()> {
    git(repo_path, &["merge", "--ff-only", to]).map(|_| ())
}

/// Put the checked-out branch at `to`, keeping uncommitted changes: git
/// refuses, changing nothing, when a changed file differs between the
/// two commits.
pub fn reset_keep(repo_path: &Path, to: &str) -> Result<()> {
    git(repo_path, &["reset", "--keep", to]).map(|_| ())
}

/// Put the checked-out branch at `to` and touch nothing else: the files
/// stay as they are, and what the commits left behind changed is staged.
pub fn reset_soft(repo_path: &Path, to: &str) -> Result<()> {
    git(repo_path, &["reset", "--soft", to]).map(|_| ())
}

/// What `branch` tracks (`origin/main`), if anything. Needs the tracked
/// ref to exist: `None` too when the upstream is gone on the remote
/// (`tracked_branch` still knows it then).
pub fn upstream_of(repo_path: &Path, branch: &str) -> Option<String> {
    git(
        repo_path,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            &format!("{branch}@{{upstream}}"),
        ],
    )
    .ok()
    .map(|name| name.trim().to_string())
    .filter(|name| !name.is_empty())
}

/// Why `name` cannot be a new branch, or `None` when it can. The text is
/// shown to the user as it is.
pub fn branch_name_problem(repo_path: &Path, name: &str) -> Option<String> {
    if name.is_empty() {
        return Some("Type a name.".into());
    }
    if git(repo_path, &["check-ref-format", "--branch", name]).is_err() {
        return Some("Not a valid branch name.".into());
    }
    ref_hash(repo_path, &format!("refs/heads/{name}"))
        .map(|_| format!("A branch named {name} exists already."))
}

/// Commits reachable from the local branch and from no other branch,
/// remote branch or tag: what deleting it would leave unreachable.
pub fn commits_only_on(repo_path: &Path, branch: &str) -> Result<usize> {
    let full = format!("refs/heads/{branch}");
    let out = git(
        repo_path,
        &[
            "rev-list",
            "--count",
            &full,
            "--not",
            // For --branches the pattern is given without refs/heads/.
            &format!("--exclude={branch}"),
            "--branches",
            "--remotes",
            "--tags",
        ],
    )?;
    Ok(out.trim().parse()?)
}

/// `git switch` with what the three kinds of switch below share. Without
/// `discard` git refuses, changing nothing, when a local change would be
/// overwritten.
fn switch(repo_path: &Path, discard: bool, args: &[&str]) -> Result<()> {
    let mut all = vec!["switch"];
    if discard {
        all.push("--discard-changes");
    }
    all.extend(args);
    git(repo_path, &all).map(|_| ())
}

/// `discard`: throw away staged and unstaged changes of tracked files
/// instead of carrying them along (untracked files are never touched).
pub fn switch_branch(repo_path: &Path, name: &str, discard: bool) -> Result<()> {
    switch(repo_path, discard, &[name])
}

/// Check out `target` (a tag, a remote branch, a hash) without a branch:
/// a detached HEAD. `discard` as in `switch_branch`.
pub fn switch_detached(repo_path: &Path, target: &str, discard: bool) -> Result<()> {
    switch(repo_path, discard, &["--detach", target])
}

/// New local branch `name` tracking `remote_branch` (`origin/x`), checked out.
pub fn switch_new_tracking(
    repo_path: &Path,
    name: &str,
    remote_branch: &str,
    discard: bool,
) -> Result<()> {
    switch(repo_path, discard, &["-c", name, "--track", remote_branch])
}

/// New local branch `name` at `start`, not checked out and tracking
/// nothing.
pub fn create_branch(repo_path: &Path, name: &str, start: &str) -> Result<()> {
    // --no-track: a branch made from origin/x on purpose says so itself.
    git(repo_path, &["branch", "--no-track", name, start]).map(|_| ())
}

/// Rename a local branch; git refuses when `new` exists already.
pub fn rename_branch(repo_path: &Path, old: &str, new: &str) -> Result<()> {
    git(repo_path, &["branch", "-m", old, new]).map(|_| ())
}

/// Always `-D`: whether commits are lost was decided (and confirmed) by the
/// caller with `commits_only_on`; `-d` judges against HEAD and the
/// upstream, which is not the question that was asked.
pub fn delete_branch(repo_path: &Path, name: &str) -> Result<()> {
    git(repo_path, &["branch", "-D", name]).map(|_| ())
}

/// `None` removes the upstream.
pub fn set_upstream(repo_path: &Path, branch: &str, upstream: Option<&str>) -> Result<()> {
    match upstream {
        Some(upstream) => git(
            repo_path,
            &["branch", &format!("--set-upstream-to={upstream}"), branch],
        ),
        None => git(repo_path, &["branch", "--unset-upstream", branch]),
    }
    .map(|_| ())
}

/// Why `name` cannot be a new tag, or `None` when it can.
pub fn tag_name_problem(repo_path: &Path, name: &str) -> Option<String> {
    if name.is_empty() {
        return Some("Type a name.".into());
    }
    let full = format!("refs/tags/{name}");
    // `check-ref-format` lets a leading `-` through, but `git tag` would
    // read such a name as an option.
    if name.starts_with('-') || git(repo_path, &["check-ref-format", &full]).is_err() {
        return Some("Not a valid tag name.".into());
    }
    tag_object(repo_path, name).map(|_| format!("A tag named {name} exists already."))
}

/// What the tag ref holds: the tag object of an annotated tag (message
/// and tagger live there), the commit of a lightweight one.
pub fn tag_object(repo_path: &Path, name: &str) -> Option<String> {
    git(
        repo_path,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/tags/{name}"),
        ],
    )
    .ok()
    .map(|object| object.trim().to_string())
    .filter(|object| !object.is_empty())
}

/// Lightweight tag, or an annotated one when there is a message.
pub fn create_tag(repo_path: &Path, name: &str, target: &str, message: Option<&str>) -> Result<()> {
    match message {
        Some(message) => git(repo_path, &["tag", "-a", "-m", message, name, target]),
        None => git(repo_path, &["tag", name, target]),
    }
    .map(|_| ())
}

/// Point the tag ref at `object` again: restores a deleted tag as it was,
/// an annotated one with its message and tagger.
pub fn restore_tag(repo_path: &Path, name: &str, object: &str) -> Result<()> {
    git(
        repo_path,
        &["update-ref", &format!("refs/tags/{name}"), object],
    )
    .map(|_| ())
}

/// Delete the tag here (not on a remote). The object stays in the
/// repository until git collects it, so `restore_tag` can bring it back.
pub fn delete_tag(repo_path: &Path, name: &str) -> Result<()> {
    git(repo_path, &["tag", "-d", name]).map(|_| ())
}

/// Stash everything, untracked files included; the hash of the stash made,
/// `None` when there was nothing to stash.
pub fn stash_all(repo_path: &Path, message: &str) -> Result<Option<String>> {
    // `git stash push` succeeds with nothing to stash too: only a new
    // top of the stash list says that a stash was made.
    let before = ref_hash(repo_path, "refs/stash");
    git(repo_path, &["stash", "push", "-u", "-m", message])?;
    let after = ref_hash(repo_path, "refs/stash");
    Ok(after.filter(|hash| Some(hash) != before.as_ref()))
}

/// Stash what a plain `git stash` takes: the staged and unstaged changes
/// of tracked files, a new file only when it is staged. Untracked files
/// stay. The hash of the stash made, `None` when there was nothing to stash.
pub fn stash_changes(repo_path: &Path, message: &str) -> Result<Option<String>> {
    let before = ref_hash(repo_path, "refs/stash");
    git(repo_path, &["stash", "push", "-m", message])?;
    let after = ref_hash(repo_path, "refs/stash");
    Ok(after.filter(|hash| Some(hash) != before.as_ref()))
}

/// Stash one file, or one folder (`dir/`) with all below it: its staged
/// and unstaged changes together, and the file itself when git does not
/// know it yet. Every other change stays as it is, staged ones staged.
/// The hash of the stash made, `None` when the path has no change.
pub fn stash_path(repo_path: &Path, message: &str, path: &str) -> Result<Option<String>> {
    let before = ref_hash(repo_path, "refs/stash");
    // -u: without it git refuses the path of an untracked file ("did not
    // match any file(s) known to git"). For a tracked file it changes nothing.
    git(
        repo_path,
        &["--literal-pathspecs", "stash", "push", "-u", "-m", message, "--", path],
    )?;
    let after = ref_hash(repo_path, "refs/stash");
    Ok(after.filter(|hash| Some(hash) != before.as_ref()))
}

/// Stash only what is staged (`git stash push --staged`, git 2.35 and
/// later); the rest of the working tree stays. The hash of the stash
/// made, `None` when nothing was staged. An error means nothing changed.
pub fn stash_staged(repo_path: &Path, message: &str) -> Result<Option<String>> {
    let before = ref_hash(repo_path, "refs/stash");
    let pushed = git(repo_path, &["stash", "push", "--staged", "-m", message]);
    let made = ref_hash(repo_path, "refs/stash").filter(|hash| Some(hash) != before.as_ref());
    let Err(refused) = pushed else {
        return Ok(made);
    };
    // git saves the stash first and takes the changes out of the working
    // tree after. When that second step fails (staged and unstaged
    // changes in the same lines of a file) the stash is there and so are
    // the changes: the stash goes again, its content is still staged.
    let Some(hash) = made else {
        return Err(refused);
    };
    let left = super::list_stashes(repo_path)?.into_iter().find(|entry| entry.hash == hash);
    match left.map(|entry| super::stash_drop(repo_path, &entry)) {
        Some(Err(kept)) => Err(Error::Cli(format!(
            "{refused}\nThe stash git made on the way is still in the list: {kept}"
        ))),
        _ => Err(refused),
    }
}

/// Apply the stash with this hash and drop it; the stash stays when it
/// does not apply cleanly.
pub fn stash_pop_hash(repo_path: &Path, hash: &str) -> Result<()> {
    stash_pop_hash_as(repo_path, hash, false)
}

/// `stash_pop_hash`; with `index` what the stash held staged is staged
/// again (`--index`), as needed for a stash of the staged changes alone.
pub fn stash_pop_hash_as(repo_path: &Path, hash: &str, index: bool) -> Result<()> {
    // Found by hash, not by position: the list may have changed since
    // the stash was made.
    let entry = super::list_stashes(repo_path)?
        .into_iter()
        .find(|entry| entry.hash == hash)
        .ok_or_else(|| {
            Error::Cli(format!(
                "stash {} is no longer in the stash list",
                &hash[..7.min(hash.len())]
            ))
        })?;
    match index {
        true => git(repo_path, &["stash", "pop", "--index", &entry.name]).map(|_| ()),
        false => super::stash_apply(repo_path, &entry, true),
    }
}

/// The staged and unstaged changes of tracked files as a stash-shaped
/// commit, without touching the working tree or the stash list. `None`
/// when there are none. The caller keeps it alive with `keep_alive`.
pub fn snapshot_changes(repo_path: &Path) -> Result<Option<String>> {
    let hash = git(
        repo_path,
        &["stash", "create", "ghh: snapshot before discard"],
    )?;
    Ok(Some(hash.trim().to_string()).filter(|hash| !hash.is_empty()))
}

/// Put the changes of a `snapshot_changes` commit back into the working
/// tree, what was staged staged again (`--index`).
pub fn apply_snapshot(repo_path: &Path, hash: &str) -> Result<()> {
    git(repo_path, &["stash", "apply", "--index", hash]).map(|_| ())
}

/// What the Changes pane of an undo entry reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangesOf {
    /// One commit (the tip a ref had): header, stat, patch.
    Commit(String),
    /// A stash-shaped commit: the changes it holds.
    Stash(String),
    /// Everything that differs between two revisions.
    Between(String, String),
    /// What differs between two revisions in these files only (names
    /// counted from the root of the working tree, not patterns).
    Paths {
        from: String,
        to: String,
        paths: Vec<String>,
    },
}

/// The text of `what`, patch included; an error when an object it names
/// is gone.
pub fn changes_text(repo_path: &Path, what: &ChangesOf) -> Result<String> {
    use super::binary::{BinarySides, describe_files};
    // File names without quotes, text that is not UTF-8 as far as it goes.
    use super::staging::cli;
    let (patch, sides) = match what {
        ChangesOf::Commit(rev) => (
            cli(
                repo_path,
                &[
                    "show",
                    "--stat",
                    "--patch",
                    // A merge: what it brought into the branch, as its
                    // stat says. git's default for a merge is a
                    // combined patch, empty when nothing conflicted,
                    // and the Files column would have no file.
                    "--diff-merges=first-parent",
                    "--date=format:%Y-%m-%d %H:%M",
                    "--format=commit %h  %an  %ad%n%s%n",
                    // A tag object is followed to its commit.
                    &format!("{rev}^{{commit}}"),
                ],
            )?,
            BinarySides::Revs {
                before: None,
                after: format!("{rev}^{{commit}}"),
            },
        ),
        // Described there already.
        ChangesOf::Stash(hash) => return super::stash_patch(repo_path, hash),
        ChangesOf::Between(from, to) => (
            cli(repo_path, &["diff", "--stat", "--patch", from, to, "--"])?,
            BinarySides::Revs {
                before: Some(from.clone()),
                after: to.clone(),
            },
        ),
        ChangesOf::Paths { from, to, paths } => {
            let root = super::worktree_root(repo_path).ok_or(Error::NoWorkdir)?;
            let mut args = vec!["--literal-pathspecs", "diff", "--stat", "--patch", from, to, "--"];
            // ponytail: the names go as arguments (`git diff` reads none
            // from its input). Past this many the diff is not narrowed,
            // so that the command line cannot grow too long: write a
            // pathspec file if that ever shows the wrong files.
            if paths.len() <= 1000 {
                args.extend(paths.iter().map(String::as_str));
            }
            (
                cli(&root, &args)?,
                BinarySides::Revs {
                    before: Some(from.clone()),
                    after: to.clone(),
                },
            )
        }
    };
    Ok(describe_files(repo_path, patch, &sides))
}

/// Hidden ref that keeps `hash` from garbage collection while an undo
/// entry needs it. Not pushed by default, not listed by `list_refs`.
pub fn keep_alive(repo_path: &Path, id: &str, hash: &str) -> Result<()> {
    git(
        repo_path,
        &["update-ref", &format!("refs/ghh/undo/{id}"), hash],
    )
    .map(|_| ())
}

/// Remove the hidden ref of `keep_alive`: git may collect the object
/// from now on. A ref that is not there is not an error.
pub fn drop_keep_alive(repo_path: &Path, id: &str) {
    let _ = git(
        repo_path,
        &["update-ref", "-d", &format!("refs/ghh/undo/{id}")],
    );
}

/// Temp repositories for the tests of this module and of the features
/// built on it.
#[cfg(test)]
pub(crate) mod testing {
    use std::path::Path;
    use std::process::Command;

    /// Run a git command that must succeed.
    pub(crate) fn run(dir: &Path, args: &[&str]) {
        let output = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        // With what git said: a failure on a build server is read from
        // its log, nobody can run the command again there.
        assert!(output.status.success(), "git {args:?} failed: {}", String::from_utf8_lossy(&output.stderr));
    }

    /// Commit `file` with the message as its only line of content.
    pub(crate) fn commit(dir: &Path, file: &str, message: &str) {
        std::fs::write(dir.join(file), format!("{message}\n")).unwrap();
        run(dir, &["add", file]);
        run(dir, &["commit", "-qm", message]);
    }

    /// A repository with a bare `origin`:
    /// main (pushed), topic (2 commits, not merged, 1 pushed), done
    /// (merged), tags v1 (lightweight) and v2 (annotated). `main` is
    /// checked out. Returns the work tree; the test removes its parent
    /// directory (work tree and origin) when it ends.
    pub(crate) fn repo(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("ghh-refs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (origin, dir) = (root.join("origin.git"), root.join("work"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&origin).unwrap();
        run(&origin, &["init", "-q", "--bare", "-b", "main"]);
        run(&dir, &["init", "-q", "-b", "main"]);
        run(&dir, &["config", "user.name", "Tester"]);
        run(&dir, &["config", "user.email", "t@t"]);
        run(&dir, &["config", "commit.gpgsign", "false"]);
        run(&dir, &["config", "tag.gpgsign", "false"]);
        run(&dir, &["remote", "add", "origin", origin.to_str().unwrap()]);
        commit(&dir, "a.txt", "root");
        run(&dir, &["tag", "v1"]);
        run(&dir, &["branch", "done"]);
        run(&dir, &["checkout", "-q", "-b", "topic"]);
        commit(&dir, "t.txt", "topic one");
        run(&dir, &["push", "-q", "-u", "origin", "topic"]);
        commit(&dir, "t.txt", "topic two");
        run(&dir, &["checkout", "-q", "main"]);
        commit(&dir, "b.txt", "main two");
        run(&dir, &["tag", "-a", "v2", "-m", "release two"]);
        run(&dir, &["push", "-q", "-u", "origin", "main"]);
        run(&dir, &["remote", "set-head", "origin", "main"]);
        dir
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{commit, repo, run};
    use super::*;

    /// The entry with this full name; panics when it is not listed.
    fn find<'a>(refs: &'a [RefEntry], full_name: &str) -> &'a RefEntry {
        refs.iter()
            .find(|entry| entry.full_name == full_name)
            .unwrap_or_else(|| panic!("{full_name} not listed"))
    }

    #[test]
    fn lists_branches_remotes_and_tags_with_their_details() {
        let dir = repo("list");
        let refs = list_refs(&dir).unwrap();
        let names = |group: RefGroup| -> Vec<&str> {
            refs.iter()
                .filter(|entry| entry.group == group)
                .map(|entry| entry.name.as_str())
                .collect()
        };
        assert_eq!(names(RefGroup::Local), ["done", "main", "topic"]);
        assert_eq!(
            names(RefGroup::Remote),
            ["origin/main", "origin/topic"],
            "origin/HEAD is not a branch"
        );
        assert_eq!(names(RefGroup::Tag), ["v1", "v2"]);

        let main = find(&refs, "refs/heads/main");
        assert!(main.is_head);
        assert_eq!(main.subject, "main two");
        assert_eq!(main.author, "Tester");
        assert_eq!(main.upstream.as_deref(), Some("origin/main"));
        assert_eq!(main.upstream_ahead_behind, Some((0, 0)));
        assert_eq!((main.hash.len(), main.updated_text.len()), (40, 16));
        assert!(main.updated > 0);

        let topic = find(&refs, "refs/heads/topic");
        assert!(!topic.is_head);
        assert_eq!(topic.upstream_ahead_behind, Some((1, 0)), "one to push");
        assert_eq!(find(&refs, "refs/heads/done").upstream, None);

        let (light, annotated) = (find(&refs, "refs/tags/v1"), find(&refs, "refs/tags/v2"));
        assert!(!light.annotated && annotated.annotated);
        assert_eq!(annotated.subject, "release two");
        assert_eq!(annotated.author, "Tester", "the tagger");
        assert_eq!(annotated.hash, main.hash, "peeled to its commit");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn a_branch_checked_out_in_another_worktree_is_marked() {
        let dir = repo("worktree");
        let other = dir.parent().unwrap().join("other");
        run(
            &dir,
            &["worktree", "add", "-q", other.to_str().unwrap(), "topic"],
        );
        let refs = list_refs(&dir).unwrap();
        let topic = find(&refs, "refs/heads/topic");
        assert!(
            topic
                .worktree
                .as_deref()
                .is_some_and(|path| path.ends_with("other")),
            "{:?}",
            topic.worktree
        );
        assert_eq!(
            find(&refs, "refs/heads/main").worktree,
            None,
            "this worktree"
        );
        assert_eq!(find(&refs, "refs/heads/done").worktree, None);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A branch whose upstream was deleted on the remote is marked as
    /// such and has no counts to push or pull.
    #[test]
    fn upstream_that_is_gone_is_said_so() {
        let dir = repo("gone");
        run(&dir, &["push", "-q", "origin", "--delete", "topic"]);
        let refs = list_refs(&dir).unwrap();
        let topic = find(&refs, "refs/heads/topic");
        assert!(topic.upstream_gone);
        assert_eq!(topic.upstream_ahead_behind, None);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn main_branch_comes_from_the_setting_the_remote_or_the_name() {
        let dir = repo("main");
        assert_eq!(
            main_branch(&dir, None).as_deref(),
            Some("refs/heads/main"),
            "origin/HEAD -> the local branch of that name"
        );
        assert_eq!(
            main_branch(&dir, Some("topic")).as_deref(),
            Some("refs/heads/topic")
        );
        assert_eq!(
            main_branch(&dir, Some("no-such")).as_deref(),
            Some("refs/heads/main"),
            "a setting that names nothing falls back to detection"
        );
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The counted way (git 2.41 and later) and the plain way of an older
    /// git agree on what is merged; only the first has counts.
    #[test]
    fn merge_info_counts_or_at_least_says_merged() {
        let dir = repo("merge");
        let prefixes = ["refs/heads", "refs/tags"];
        let counted = merge_info(&dir, "refs/heads/main", &prefixes).unwrap();
        assert_eq!(
            counted["refs/heads/topic"],
            MergeInfo {
                ahead: Some(2),
                behind: Some(1),
                merged: false
            }
        );
        assert!(counted["refs/heads/done"].merged);
        assert!(counted["refs/heads/main"].merged);
        assert!(counted["refs/tags/v2"].merged);

        // What an old git gives: no counts, same verdict.
        let plain = merge_info_plain(&dir, "refs/heads/main", &prefixes).unwrap();
        assert_eq!(plain.len(), counted.len());
        for (name, info) in &plain {
            assert_eq!(info.merged, counted[name].merged, "{name}");
            assert_eq!(info.ahead, None);
        }
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn ref_log_marks_what_is_not_in_main() {
        let dir = repo("log");
        let stop = AtomicBool::new(false);
        let ref_log = |name: &str, base: Option<&str>, limit: usize| {
            ref_log(&dir, name, base, limit, "", &stop)
        };
        let lines = ref_log("refs/heads/topic", Some("refs/heads/main"), 30).unwrap();
        let shown: Vec<(&str, bool)> = lines
            .iter()
            .map(|line| (line.subject.as_str(), line.only_here))
            .collect();
        assert_eq!(
            shown,
            [("topic two", true), ("topic one", true), ("root", false)]
        );
        assert_eq!(lines[0].author, "Tester");
        assert_eq!(lines[0].date.len(), 16);

        let main = ref_log("refs/heads/main", Some("refs/heads/main"), 30).unwrap();
        assert!(main.iter().all(|line| !line.only_here));
        assert_eq!(ref_log("refs/heads/main", None, 1).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The filter of the commits pane: every word, in the subject or the
    /// author whatever the case, or the start of the hash; through the
    /// whole history, up to the limit.
    #[test]
    fn ref_log_filter_looks_through_the_whole_history() {
        let dir = repo("log-filter");
        run(&dir, &["checkout", "-q", "topic"]);
        for n in 0..40 {
            let (who, what) = if n % 2 == 0 { ("Ann", "even") } else { ("Bob", "odd") };
            let author = format!("--author={who} <a@b>");
            run(&dir, &["commit", "-q", "--allow-empty", &author, "-m", &format!("fill {what} n{n}")]);
        }
        let stop = AtomicBool::new(false);
        let found = |filter: &str, limit: usize| -> Vec<String> {
            ref_log(&dir, "refs/heads/topic", Some("refs/heads/main"), limit, filter, &stop)
                .unwrap()
                .into_iter()
                .map(|line| line.subject)
                .collect()
        };
        // Under 40 newer commits, past any limit of rows.
        assert_eq!(found("TOPIC", 30), ["topic two", "topic one"]);
        assert_eq!(found("one topic", 30), ["topic one"], "both words, any order");
        assert_eq!(found("ann", 100).len(), 20, "the author");
        // "n38": no start of a hash, as a bare number could be.
        assert_eq!(found("ann n38", 100), ["fill even n38"]);
        assert_eq!(found("fill", 7).len(), 7, "the newest up to the limit");
        assert_eq!(found("fill", 7)[0], "fill odd n39");
        assert!(found("nothing-like-it", 30).is_empty());
        // The root commit is in main: found, and not marked.
        let root = ref_log(&dir, "refs/heads/topic", Some("refs/heads/main"), 30, "root", &stop).unwrap();
        assert_eq!((root.len(), root[0].only_here), (1, false));
        let hash = &root[0].hash;
        assert_eq!(found(&hash[..9], 30), ["root"], "the start of the hash");
        assert!(found(&hash[5..14], 30).is_empty(), "not its middle");
        // Told to stop: what was found so far, here nothing.
        stop.store(true, Ordering::Relaxed);
        assert!(found("fill", 30).is_empty());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn checkout_history_is_newest_first() {
        let dir = repo("history");
        // repo(): main -> topic -> main.
        assert_eq!(checkout_history(&dir), ["main", "topic"]);
        run(&dir, &["checkout", "-q", "done"]);
        assert_eq!(checkout_history(&dir), ["done", "main", "topic"]);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn track_text_is_parsed() {
        assert_eq!(parse_track("ahead 2, behind 1"), (2, 1));
        assert_eq!(parse_track("ahead 3"), (3, 0));
        assert_eq!(parse_track("behind 4"), (0, 4));
        assert_eq!(parse_track(""), (0, 0));
    }

    /// Names of the local branches.
    fn branches(dir: &Path) -> Vec<String> {
        list_refs(dir)
            .unwrap()
            .into_iter()
            .filter(|entry| entry.group == RefGroup::Local)
            .map(|entry| entry.name)
            .collect()
    }

    /// The local actions on a branch, one after another, each checked by
    /// what git says afterwards; a checked-out branch is not deleted.
    #[test]
    fn switch_create_rename_delete_and_upstream() {
        let dir = repo("actions");
        assert_eq!(operation_in_progress(&dir), None);
        assert_eq!(current_branch(&dir).as_deref(), Some("main"));

        switch_branch(&dir, "topic", false).unwrap();
        assert_eq!(current_branch(&dir).as_deref(), Some("topic"));
        switch_detached(&dir, "v1", false).unwrap();
        assert_eq!(current_branch(&dir), None, "detached");
        switch_branch(&dir, "main", false).unwrap();

        // A remote branch nobody tracks yet gets its local branch.
        run(&dir, &["push", "-q", "origin", "done:shared"]);
        switch_new_tracking(&dir, "shared", "origin/shared", false).unwrap();
        assert_eq!(current_branch(&dir).as_deref(), Some("shared"));
        assert_eq!(
            upstream_of(&dir, "shared").as_deref(),
            Some("origin/shared")
        );
        switch_branch(&dir, "main", false).unwrap();

        create_branch(&dir, "new", "topic").unwrap();
        assert_eq!(
            ref_hash(&dir, "refs/heads/new"),
            ref_hash(&dir, "refs/heads/topic")
        );
        assert_eq!(upstream_of(&dir, "new"), None);
        rename_branch(&dir, "new", "renamed").unwrap();
        assert!(branches(&dir).contains(&"renamed".to_string()));
        assert_eq!(ref_hash(&dir, "refs/heads/new"), None);

        set_upstream(&dir, "renamed", Some("origin/topic")).unwrap();
        assert_eq!(
            upstream_of(&dir, "renamed").as_deref(),
            Some("origin/topic")
        );
        set_upstream(&dir, "renamed", None).unwrap();
        assert_eq!(upstream_of(&dir, "renamed"), None);

        // `renamed` shares its commits with topic; topic's second commit
        // is on topic and renamed only.
        assert_eq!(commits_only_on(&dir, "renamed").unwrap(), 0);
        delete_branch(&dir, "renamed").unwrap();
        assert_eq!(
            commits_only_on(&dir, "topic").unwrap(),
            1,
            "the unpushed one"
        );
        assert_eq!(commits_only_on(&dir, "done").unwrap(), 0);
        assert!(
            delete_branch(&dir, "main").is_err(),
            "checked out: git refuses"
        );
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn branch_names_are_checked() {
        let dir = repo("names");
        assert_eq!(branch_name_problem(&dir, "fine/name"), None);
        assert!(branch_name_problem(&dir, "").is_some());
        assert!(branch_name_problem(&dir, "bad name").is_some());
        assert!(branch_name_problem(&dir, "a..b").is_some());
        assert!(
            branch_name_problem(&dir, "topic")
                .unwrap()
                .contains("exists already")
        );
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A stash of one path takes that file whole, a new file or a folder
    /// of new files too, and leaves every other change, staged or not.
    #[test]
    fn one_path_is_stashed_and_the_rest_stays() {
        let dir = repo("stash-path");
        let status = |dir: &Path| git(dir, &["status", "--porcelain"]).unwrap();
        assert_eq!(stash_path(&dir, "nothing", "a.txt").unwrap(), None, "no change of the path");

        std::fs::write(dir.join("a.txt"), "staged\n").unwrap();
        run(&dir, &["add", "a.txt"]);
        std::fs::write(dir.join("a.txt"), "and not staged\n").unwrap();
        std::fs::write(dir.join("b.txt"), "edited\n").unwrap();
        run(&dir, &["add", "b.txt"]);
        std::fs::write(dir.join("new.txt"), "new\n").unwrap();
        std::fs::create_dir(dir.join("dir")).unwrap();
        std::fs::write(dir.join("dir/inside.txt"), "new\n").unwrap();

        let stash = stash_path(&dir, "one", "a.txt").unwrap().unwrap();
        assert_eq!(status(&dir), "M  b.txt\n?? dir/\n?? new.txt\n", "both parts of a.txt went");
        assert!(stash_path(&dir, "new", "new.txt").unwrap().is_some());
        assert!(stash_path(&dir, "folder", "dir/").unwrap().is_some());
        assert_eq!(status(&dir), "M  b.txt\n");
        assert!(!dir.join("dir").exists());

        // Each comes back by its hash; a.txt as it was in the working tree.
        stash_pop_hash(&dir, &stash).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "and not staged\n");
        assert_eq!(super::super::list_stashes(&dir).unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The two ways uncommitted changes get past a switch: stashed and
    /// popped again, or discarded with a snapshot that brings them back.
    #[test]
    fn changes_survive_a_switch_as_stash_or_snapshot() {
        let dir = repo("changes");
        let read = |file: &str| std::fs::read_to_string(dir.join(file)).unwrap_or_default();
        assert_eq!(stash_all(&dir, "nothing").unwrap(), None, "clean tree");

        // Stash and back.
        std::fs::write(dir.join("b.txt"), "edited\n").unwrap();
        std::fs::write(dir.join("untracked.txt"), "new\n").unwrap();
        let stash = stash_all(&dir, "ghh: before switch").unwrap().unwrap();
        assert!(!dir.join("untracked.txt").exists(), "untracked stashed too");
        switch_branch(&dir, "topic", false).unwrap();
        switch_branch(&dir, "main", false).unwrap();
        stash_pop_hash(&dir, &stash).unwrap();
        assert_eq!(read("b.txt"), "edited\n");
        assert_eq!(read("untracked.txt"), "new\n");
        assert!(stash_pop_hash(&dir, &stash).is_err(), "popped: gone");

        // Discard, with a snapshot to come back from.
        let snapshot = snapshot_changes(&dir).unwrap().unwrap();
        keep_alive(&dir, "t1", &snapshot).unwrap();
        assert_eq!(
            ref_hash(&dir, "refs/ghh/undo/t1").as_deref(),
            Some(snapshot.as_str())
        );
        switch_branch(&dir, "topic", true).unwrap();
        switch_branch(&dir, "main", false).unwrap();
        assert_eq!(read("b.txt"), "main two\n", "discarded");
        assert_eq!(read("untracked.txt"), "new\n", "untracked never touched");
        apply_snapshot(&dir, &snapshot).unwrap();
        assert_eq!(read("b.txt"), "edited\n", "and back");
        drop_keep_alive(&dir, "t1");
        assert_eq!(ref_hash(&dir, "refs/ghh/undo/t1"), None);
        assert!(
            list_refs(&dir)
                .unwrap()
                .iter()
                .all(|e| !e.full_name.contains("ghh")),
            "hidden refs are not listed"
        );
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn tags_are_created_deleted_and_restored_as_they_were() {
        let dir = repo("tags");
        assert_eq!(tag_name_problem(&dir, "v3"), None);
        assert!(tag_name_problem(&dir, "").is_some());
        assert!(tag_name_problem(&dir, "bad tag").is_some());
        assert!(tag_name_problem(&dir, "-x").is_some());
        assert!(
            tag_name_problem(&dir, "v1")
                .unwrap()
                .contains("exists already")
        );

        create_tag(&dir, "light", "refs/heads/topic", None).unwrap();
        create_tag(&dir, "noted", "refs/heads/topic", Some("a note")).unwrap();
        let refs = list_refs(&dir).unwrap();
        let (light, noted) = (
            find(&refs, "refs/tags/light"),
            find(&refs, "refs/tags/noted"),
        );
        assert!(!light.annotated && noted.annotated);
        assert_eq!(noted.subject, "a note");
        assert_eq!(light.hash, noted.hash);
        assert_ne!(
            tag_object(&dir, "noted").unwrap(),
            noted.hash,
            "its own object"
        );

        // Deleted and restored: the same object, message included.
        let object = tag_object(&dir, "noted").unwrap();
        delete_tag(&dir, "noted").unwrap();
        assert_eq!(tag_object(&dir, "noted"), None);
        restore_tag(&dir, "noted", &object).unwrap();
        let refs = list_refs(&dir).unwrap();
        let noted = find(&refs, "refs/tags/noted");
        assert!(noted.annotated);
        assert_eq!(noted.subject, "a note");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn a_rebase_in_progress_is_seen() {
        let dir = repo("progress");
        // topic and main both touch... make a conflict: same file, two sides.
        run(&dir, &["checkout", "-q", "topic"]);
        commit(&dir, "b.txt", "topic side");
        let rebase = Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["rebase", "main"])
            .output()
            .unwrap();
        assert!(!rebase.status.success(), "conflict expected");
        assert_eq!(operation_in_progress(&dir), Some("rebase"));
        run(&dir, &["rebase", "--abort"]);
        assert_eq!(operation_in_progress(&dir), None);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Hash of the checked-out commit.
    fn head(dir: &Path) -> String {
        ref_hash(dir, "HEAD").unwrap()
    }

    /// A git command that is expected to stop on a conflict.
    fn stops(dir: &Path, args: &[&str]) {
        let output = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        assert!(!output.status.success(), "git {args:?}: conflict expected");
    }

    /// A commit as the questions and the undo list write it; a tag
    /// object is followed to its commit; what is gone gives nothing.
    #[test]
    fn a_commit_is_summed_up_as_hash_subject_and_author() {
        let dir = repo("summary");
        let main = ref_hash(&dir, "refs/heads/main").unwrap();
        let expected = format!("{} \"main two\" (Tester)", &main[..7]);
        assert_eq!(commit_summary(&dir, "refs/heads/main").as_deref(), Some(expected.as_str()));
        assert_eq!(commit_summary(&dir, &main).as_deref(), Some(expected.as_str()));
        let object = tag_object(&dir, "v2").unwrap();
        assert_ne!(object, main, "an annotated tag is its own object");
        assert_eq!(commit_summary(&dir, &object).as_deref(), Some(expected.as_str()));
        assert_eq!(commit_summary(&dir, &"0".repeat(40)), None);
        assert_eq!(commit_summary(&dir, "refs/heads/no-such"), None);
        // `ref_hash` peels the same way, and says no for what is not there.
        assert_eq!(ref_hash(&dir, "refs/tags/v2"), Some(main));
        assert_eq!(ref_hash(&dir, "refs/heads/no-such"), None);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The questions count with these: is a commit under another, how
    /// many commits a range has, how far two branches are apart, which
    /// files differ.
    #[test]
    fn commits_are_counted_and_compared() {
        let dir = repo("counting");
        let (main, topic) = ("refs/heads/main", "refs/heads/topic");
        assert!(is_ancestor(&dir, "v1", main));
        assert!(is_ancestor(&dir, main, main), "a commit is under itself");
        assert!(!is_ancestor(&dir, main, "v1"));
        assert!(!is_ancestor(&dir, topic, main), "not merged");
        assert!(!is_ancestor(&dir, "no-such", main), "what is gone is under nothing");

        assert_eq!(count_commits(&dir, &["refs/heads/main..refs/heads/topic"]), 2);
        assert_eq!(count_commits(&dir, &[topic, "--not", "--remotes=origin"]), 1, "the unpushed one");
        assert_eq!(count_commits(&dir, &[main]), 2);
        assert_eq!(count_commits(&dir, &["no-such..refs/heads/main"]), 0, "an error counts nothing");

        assert_eq!(ahead_behind(&dir, topic, main), Some((2, 1)));
        assert_eq!(ahead_behind(&dir, main, topic), Some((1, 2)));
        assert_eq!(ahead_behind(&dir, main, "refs/remotes/origin/main"), Some((0, 0)));
        assert_eq!(ahead_behind(&dir, main, "no-such"), None);

        let mut files = files_between(&dir, main, topic);
        files.sort_unstable();
        assert_eq!(files, ["b.txt", "t.txt"]);
        assert!(files_between(&dir, main, main).is_empty());
        assert!(files_between(&dir, main, "no-such").is_empty());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// What a branch is set to track comes from the configuration, so it
    /// is still known when the remote branch is gone — where
    /// `upstream_of`, which needs the ref, has no answer.
    #[test]
    fn what_a_branch_tracks_is_known_after_the_remote_branch_is_gone() {
        let dir = repo("tracked");
        let origin = dir.parent().unwrap().join("origin.git");
        assert_eq!(tracked_branch(&dir, "topic"), Some(("origin".into(), "topic".into())));
        assert_eq!(tracked_branch(&dir, "done"), None, "tracks nothing");
        assert_eq!(tracked_branch(&dir, "no-such"), None);
        // A local branch as upstream is not a remote to fetch.
        run(&dir, &["branch", "-q", "-u", "main", "done"]);
        assert_eq!(tracked_branch(&dir, "done"), None);
        assert_eq!(upstream_of(&dir, "done").as_deref(), Some("main"));

        run(&origin, &["branch", "-q", "-D", "topic"]);
        run(&dir, &["fetch", "-q", "--prune", "origin"]);
        assert_eq!(upstream_of(&dir, "topic"), None);
        assert_eq!(tracked_branch(&dir, "topic"), Some(("origin".into(), "topic".into())));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The three ways the checked-out branch is moved by a pull, a reset
    /// and their undo: forward only (refused when that is not possible),
    /// keeping uncommitted changes (refused when they would be lost), and
    /// softly (what the commits changed stays, staged).
    #[test]
    fn the_branch_moves_forward_back_and_softly_without_losing_changes() {
        let dir = repo("moves");
        let read = |file: &str| std::fs::read_to_string(dir.join(file)).unwrap_or_default();
        let root = ref_hash(&dir, "refs/tags/v1").unwrap();
        let pushed = ref_hash(&dir, "refs/remotes/origin/topic").unwrap();
        run(&dir, &["checkout", "-q", "topic"]);
        run(&dir, &["reset", "-q", "--hard", "v1"]);
        // A change in a file none of the moves touches.
        std::fs::write(dir.join("a.txt"), "mine\n").unwrap();

        fast_forward(&dir, "origin/topic").unwrap();
        assert_eq!((head(&dir), read("a.txt").as_str()), (pushed.clone(), "mine\n"));
        assert_eq!(read("t.txt"), "topic one\n");
        assert!(fast_forward(&dir, "main").is_err(), "diverged: not a fast-forward");
        assert_eq!(head(&dir), pushed);

        // A change in a file the move would rewrite: refused, kept.
        std::fs::write(dir.join("t.txt"), "edited\n").unwrap();
        assert!(reset_keep(&dir, &root).is_err());
        assert_eq!((head(&dir), read("t.txt").as_str()), (pushed.clone(), "edited\n"));
        run(&dir, &["checkout", "-q", "--", "t.txt"]);
        reset_keep(&dir, &root).unwrap();
        assert_eq!((head(&dir), read("a.txt").as_str()), (root.clone(), "mine\n"));
        assert!(!dir.join("t.txt").exists(), "the file of the commit left behind is gone");

        // An untracked file where the incoming commit has one: refused.
        std::fs::write(dir.join("t.txt"), "in the way\n").unwrap();
        assert!(fast_forward(&dir, "origin/topic").is_err());
        assert_eq!((head(&dir), read("t.txt").as_str()), (root.clone(), "in the way\n"));
        std::fs::remove_file(dir.join("t.txt")).unwrap();
        fast_forward(&dir, "origin/topic").unwrap();

        reset_soft(&dir, &root).unwrap();
        assert_eq!(head(&dir), root);
        assert_eq!(read("t.txt"), "topic one\n", "the files stay");
        let status = crate::git::load_status(&dir).unwrap();
        let state = |path: &str| {
            let file = status.iter().find(|file| file.path == path).unwrap();
            (file.stage_state.clone(), file.status_char)
        };
        assert_eq!(state("t.txt"), (crate::git::StageState::Staged, 'A'), "what the commit added is staged");
        assert_eq!(state("a.txt"), (crate::git::StageState::Unstaged, 'M'), "what was not staged is not");
        assert_eq!(current_branch(&dir).as_deref(), Some("topic"), "still on the branch");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// What the Changes pane of the undo list reads: one commit with its
    /// header, stat and patch (a tag object is followed), a stash, what
    /// differs between two revisions — and an error for what is gone.
    #[test]
    fn changes_are_read_for_a_commit_a_stash_and_a_range() {
        let dir = repo("changes-text");
        let topic = ref_hash(&dir, "refs/heads/topic").unwrap();
        let text = changes_text(&dir, &ChangesOf::Commit(topic.clone())).unwrap();
        assert!(text.starts_with(&format!("commit {}  Tester  ", &topic[..7])), "{text}");
        assert!(text.contains("\ntopic two\n"), "{text}");
        assert!(text.contains("t.txt | 2 +-"), "the stat: {text}");
        assert!(text.contains("-topic one\n+topic two"), "the patch: {text}");

        let tagged = changes_text(&dir, &ChangesOf::Commit(tag_object(&dir, "v2").unwrap())).unwrap();
        assert!(tagged.contains("\nmain two\n") && tagged.contains("+main two"), "{tagged}");

        // A merge without a conflict: the patch of what it brought in,
        // not git's empty combined one.
        let merged = repo("changes-text-merge");
        run(&merged, &["checkout", "-q", "main"]);
        run(&merged, &["merge", "-q", "--no-ff", "-m", "Merge topic", "topic"]);
        let text = changes_text(&merged, &ChangesOf::Commit("HEAD".into())).unwrap();
        assert!(text.contains("\nMerge topic\n") && text.contains("t.txt |"), "{text}");
        assert!(text.contains("diff --git a/t.txt b/t.txt"), "the patch of the merge: {text}");
        let _ = std::fs::remove_dir_all(merged.parent().unwrap());

        std::fs::write(dir.join("a.txt"), "stashed\n").unwrap();
        let stash = stash_all(&dir, "for the pane").unwrap().unwrap();
        let stashed = changes_text(&dir, &ChangesOf::Stash(stash)).unwrap();
        assert!(stashed.contains("-root\n+stashed"), "{stashed}");

        let between =
            changes_text(&dir, &ChangesOf::Between("refs/heads/main".into(), topic.clone())).unwrap();
        assert!(between.contains("b.txt") && between.contains("t.txt"), "{between}");
        assert!(between.contains("-main two") && between.contains("+topic two"), "{between}");
        let same = changes_text(&dir, &ChangesOf::Between(topic.clone(), topic.clone())).unwrap();
        assert!(same.trim().is_empty(), "nothing differs: {same}");

        // (Not all digits: `git stash show` reads those as a position.)
        let gone = "deadbeef".repeat(5);
        assert!(changes_text(&dir, &ChangesOf::Commit(gone.clone())).is_err());
        assert!(changes_text(&dir, &ChangesOf::Stash(gone.clone())).is_err());
        assert!(changes_text(&dir, &ChangesOf::Between(gone, topic)).is_err());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A merge and a cherry-pick that stopped are named as what they are.
    #[test]
    fn a_merge_and_a_cherry_pick_in_progress_are_named() {
        let dir = repo("progress-kinds");
        run(&dir, &["checkout", "-q", "topic"]);
        commit(&dir, "b.txt", "topic side");
        stops(&dir, &["merge", "main"]);
        assert_eq!(operation_in_progress(&dir), Some("merge"));
        run(&dir, &["merge", "--abort"]);
        assert_eq!(operation_in_progress(&dir), None);
        stops(&dir, &["cherry-pick", "main"]);
        assert_eq!(operation_in_progress(&dir), Some("cherry-pick"));
        run(&dir, &["cherry-pick", "--abort"]);
        assert_eq!(operation_in_progress(&dir), None);
        // A directory that is no repository has nothing in progress.
        assert_eq!(operation_in_progress(dir.parent().unwrap().parent().unwrap()), None);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A snapshot holds staged and unstaged changes without touching the
    /// tree or the stash list; nothing changed, no snapshot. A stash
    /// popped by its hash is the right one, wherever it is in the list.
    #[test]
    fn a_snapshot_leaves_the_tree_alone_and_a_stash_is_popped_by_its_hash() {
        let dir = repo("snapshot");
        let read = |file: &str| std::fs::read_to_string(dir.join(file)).unwrap_or_default();
        assert_eq!(snapshot_changes(&dir).unwrap(), None, "clean tree");
        std::fs::write(dir.join("a.txt"), "staged\n").unwrap();
        run(&dir, &["add", "a.txt"]);
        std::fs::write(dir.join("b.txt"), "unstaged\n").unwrap();
        let snapshot = snapshot_changes(&dir).unwrap().unwrap();
        assert_eq!((read("a.txt").as_str(), read("b.txt").as_str()), ("staged\n", "unstaged\n"));
        assert!(crate::git::list_stashes(&dir).unwrap().is_empty(), "not in the stash list");
        run(&dir, &["reset", "-q", "--hard"]);
        apply_snapshot(&dir, &snapshot).unwrap();
        assert_eq!((read("a.txt").as_str(), read("b.txt").as_str()), ("staged\n", "unstaged\n"));
        assert!(crate::git::has_staged_changes(&dir), "what was staged is staged again");

        // Two stashes: the older one is asked for by its hash.
        let older = stash_all(&dir, "older").unwrap().unwrap();
        std::fs::write(dir.join("b.txt"), "newer\n").unwrap();
        let newer = stash_all(&dir, "newer").unwrap().unwrap();
        assert_ne!(older, newer);
        stash_pop_hash(&dir, &older).unwrap();
        assert_eq!(read("a.txt"), "staged\n");
        let left = crate::git::list_stashes(&dir).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].hash, newer);
        let gone = stash_pop_hash(&dir, &older).unwrap_err().to_string();
        assert!(gone.contains("is no longer in the stash list"), "{gone}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

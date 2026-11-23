//! Branches and tags as a list (`for-each-ref`), with what the Refs screen
//! shows about each: last update, author, subject, upstream, merged into
//! the main branch or not, and the last commits of a ref. Read-only.

use super::{Error, Result};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefGroup {
    Local,
    Remote,
    Tag,
}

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
    pub behind: Option<usize>,
    /// Everything on the ref is in the main branch.
    pub merged: bool,
}

/// One line of the preview pane.
#[derive(Debug, Clone, PartialEq)]
pub struct RefLogLine {
    pub short_hash: String,
    pub date: String,
    pub author: String,
    pub subject: String,
    /// Not in the main branch: the ref's own work.
    pub only_here: bool,
}

const DATE_FORMAT: &str = "format-local:%Y-%m-%d %H:%M";
/// Between the fields of one record; cannot occur in a ref name, and a
/// subject or author holding it would only be cut short.
const FIELD: char = '\u{1f}';

fn git(repo_path: &Path, args: &[&str]) -> Result<String> {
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
        "%(refname:short)",
        "%(objecttype)",
        "%(objectname)",
        "%(*objectname)",
        "%(creatordate:unix)",
        &format!("%(creatordate:{DATE_FORMAT})"),
        "%(authorname)",
        "%(taggername)",
        "%(subject)",
        "%(upstream:short)",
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

fn parse_ref_line(line: &str) -> Option<RefEntry> {
    let fields: Vec<&str> = line.split(FIELD).collect();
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
        Err(_) => merge_info_plain(repo_path, base, prefixes),
    }
}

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

pub(crate) fn merge_info_plain(
    repo_path: &Path,
    base: &str,
    prefixes: &[&str],
) -> Result<HashMap<String, MergeInfo>> {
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

/// The last `limit` commits of `full_name`, newest first, those missing
/// from `base` marked.
pub fn ref_log(
    repo_path: &Path,
    full_name: &str,
    base: Option<&str>,
    limit: usize,
) -> Result<Vec<RefLogLine>> {
    let limit = limit.to_string();
    let only_here: HashSet<String> = match base {
        Some(base) if base != full_name => git(
            repo_path,
            &[
                "rev-list",
                "-n",
                &limit,
                &format!("{base}..{full_name}"),
                "--",
            ],
        )?
        .lines()
        .map(String::from)
        .collect(),
        _ => HashSet::new(),
    };
    let out = git(
        repo_path,
        &[
            "log",
            "-n",
            &limit,
            &format!("--date={DATE_FORMAT}"),
            "--format=%H%x1f%h%x1f%cd%x1f%an%x1f%s",
            full_name,
            "--",
        ],
    )?;
    Ok(out
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split(FIELD).collect();
            let [hash, short_hash, date, author, subject] = fields[..] else {
                return None;
            };
            Some(RefLogLine {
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
pub fn checkout_history(repo_path: &Path) -> Vec<String> {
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

/// What `branch` tracks (`origin/main`), if anything.
/// `ancestor` is `descendant` or lies under it in the history.
pub fn is_ancestor(repo_path: &Path, ancestor: &str, descendant: &str) -> bool {
    git(repo_path, &["merge-base", "--is-ancestor", ancestor, descendant]).is_ok()
}

/// How many commits `rev_list` arguments name (`["a..b"]`, `["x", "--not", "--remotes=origin"]`).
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
    let remote = config("remote").filter(|remote| remote != ".")?;
    let merge = config("merge")?;
    Some((remote, merge.strip_prefix("refs/heads/")?.to_string()))
}

/// Commits only in `ours` and only in `theirs`: `(ahead, behind)`.
pub fn ahead_behind(repo_path: &Path, ours: &str, theirs: &str) -> Option<(usize, usize)> {
    let out = git(
        repo_path,
        &["rev-list", "--left-right", "--count", &format!("{ours}...{theirs}")],
    )
    .ok()?;
    let mut counts = out.split_whitespace().map(|n| n.parse().ok());
    Some((counts.next()??, counts.next()??))
}

/// Paths that differ between two commits.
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

/// Why `name` cannot be a new branch, or `None` when it can.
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

pub fn create_branch(repo_path: &Path, name: &str, start: &str) -> Result<()> {
    // --no-track: a branch made from origin/x on purpose says so itself.
    git(repo_path, &["branch", "--no-track", name, start]).map(|_| ())
}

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

pub fn delete_tag(repo_path: &Path, name: &str) -> Result<()> {
    git(repo_path, &["tag", "-d", name]).map(|_| ())
}

/// Stash everything, untracked files included; the hash of the stash made,
/// `None` when there was nothing to stash.
pub fn stash_all(repo_path: &Path, message: &str) -> Result<Option<String>> {
    let before = ref_hash(repo_path, "refs/stash");
    git(repo_path, &["stash", "push", "-u", "-m", message])?;
    let after = ref_hash(repo_path, "refs/stash");
    Ok(after.filter(|hash| Some(hash) != before.as_ref()))
}

/// Apply the stash with this hash and drop it; the stash stays when it
/// does not apply cleanly.
pub fn stash_pop_hash(repo_path: &Path, hash: &str) -> Result<()> {
    let entry = super::list_stashes(repo_path)?
        .into_iter()
        .find(|entry| entry.hash == hash)
        .ok_or_else(|| {
            Error::Cli(format!(
                "stash {} is no longer in the stash list",
                &hash[..7.min(hash.len())]
            ))
        })?;
    super::stash_apply(repo_path, &entry, true)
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
}

/// The text of `what`, patch included; an error when an object it names
/// is gone.
pub fn changes_text(repo_path: &Path, what: &ChangesOf) -> Result<String> {
    use super::binary::{BinarySides, describe_binaries};
    let (patch, sides) = match what {
        ChangesOf::Commit(rev) => (
            git(
                repo_path,
                &[
                    "show",
                    "--stat",
                    "--patch",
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
            git(repo_path, &["diff", "--stat", "--patch", from, to, "--"])?,
            BinarySides::Revs {
                before: Some(from.clone()),
                after: to.clone(),
            },
        ),
    };
    Ok(describe_binaries(repo_path, patch, &sides))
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

    pub(crate) fn run(dir: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?} failed");
    }

    pub(crate) fn commit(dir: &Path, file: &str, message: &str) {
        std::fs::write(dir.join(file), format!("{message}\n")).unwrap();
        run(dir, &["add", file]);
        run(dir, &["commit", "-qm", message]);
    }

    /// A repository with a bare `origin`:
    /// main (pushed), topic (2 commits, not merged, 1 pushed), done
    /// (merged), tags v1 (lightweight) and v2 (annotated).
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
        let lines = ref_log(&dir, "refs/heads/topic", Some("refs/heads/main"), 30).unwrap();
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

        let main = ref_log(&dir, "refs/heads/main", Some("refs/heads/main"), 30).unwrap();
        assert!(main.iter().all(|line| !line.only_here));
        assert_eq!(ref_log(&dir, "refs/heads/main", None, 1).unwrap().len(), 1);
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

    fn branches(dir: &Path) -> Vec<String> {
        list_refs(dir)
            .unwrap()
            .into_iter()
            .filter(|entry| entry.group == RefGroup::Local)
            .map(|entry| entry.name)
            .collect()
    }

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
}

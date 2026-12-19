//! The local half of a pull whose branches have both moved on: rebase or
//! merge, and the way through a conflict (continue, abort). No network
//! here; the fetch is `remote.rs`. Ticket G-0015, phase 2.

use super::{Error, Result};
use std::path::Path;
use std::process::Command;

/// Outcome text of a command that may stop on a conflict: stopping is not
/// an error of ghh, the caller looks at the repository to see what
/// happened. `Err` only when git could not be run.
pub(super) fn run(repo_path: &Path, args: &[&str]) -> Result<String> {
    run_with(repo_path, args, &[])
}

/// `run` with environment variables on top of ghh's own.
pub(super) fn run_with(repo_path: &Path, args: &[&str], env: &[(&str, String)]) -> Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(args)
        .envs(env.iter().map(|(name, value)| (name, value)))
        // Never an editor behind the TUI: messages are taken as they are.
        .env("GIT_EDITOR", "true")
        .stdin(std::process::Stdio::null())
        .output()?;
    let said = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_string();
    // What git said on stderr when it said something there, else stdout.
    Ok(match (said(&output.stderr), said(&output.stdout)) {
        (err, _) if !err.is_empty() => err,
        (_, out) => out,
    })
}

/// A command that has to work: what it printed, or git's stderr as the
/// error when it failed.
pub(super) fn checked(repo_path: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(args)
        .env("GIT_EDITOR", "true")
        .output()?;
    if !output.status.success() {
        return Err(Error::Cli(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// A value of git's configuration, as the user set it anywhere.
/// `None` when it is not set or empty.
pub fn config_value(repo_path: &Path, key: &str) -> Option<String> {
    checked(repo_path, &["config", "--get", key])
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// Replay the local commits on top of `upstream`. `keep_merges`: local
/// merge commits stay merges (`pull.rebase = merges`). `leave`: the
/// commits of this ref stay behind (`--onto`). `Ok` also when it stopped
/// on a conflict: see `run`.
pub fn rebase_onto(repo_path: &Path, upstream: &str, keep_merges: bool, leave: Option<&str>) -> Result<String> {
    let mut args = vec!["rebase"];
    if keep_merges {
        args.push("--rebase-merges");
    }
    match leave {
        Some(leave) => args.extend(["--onto", upstream, leave]),
        None => args.push(upstream),
    }
    run(repo_path, &args)
}

/// Merge `upstream` into the checked-out branch, with git's own message.
pub fn merge_from(repo_path: &Path, upstream: &str) -> Result<String> {
    run(repo_path, &["merge", "--no-edit", upstream])
}

/// The same, with a merge commit also where the branch could just be
/// moved forward.
pub fn merge_commit_from(repo_path: &Path, other: &str) -> Result<String> {
    run(repo_path, &["merge", "--no-edit", "--no-ff", other])
}

/// Go on after the conflicts were resolved and staged.
pub fn continue_rebase(repo_path: &Path) -> Result<String> {
    run(repo_path, &["rebase", "--continue"])
}

/// Conclude a merge whose conflicts were resolved and staged.
pub fn conclude_merge(repo_path: &Path) -> Result<String> {
    run(repo_path, &["commit", "--no-edit"])
}

/// Back to exactly where the branch was before the rebase / merge.
pub fn abort_rebase(repo_path: &Path) -> Result<()> {
    checked(repo_path, &["rebase", "--abort"]).map(|_| ())
}

/// The same for a merge that stopped on a conflict.
pub fn abort_merge(repo_path: &Path) -> Result<()> {
    checked(repo_path, &["merge", "--abort"]).map(|_| ())
}

/// Files that still have a conflict to resolve. Empty when there are
/// none, and when git fails.
pub fn conflict_files(repo_path: &Path) -> Vec<String> {
    checked(
        repo_path,
        &["-c", "core.quotePath=false", "diff", "--name-only", "--diff-filter=U"],
    )
    .map(|out| out.lines().map(String::from).collect())
    .unwrap_or_default()
}

/// Subjects of the newest `count` commits of `range` (`a..b`).
pub fn subjects(repo_path: &Path, range: &str, count: usize) -> Vec<String> {
    checked(
        repo_path,
        &["log", "--format=%s", &format!("-{count}"), range],
    )
    .map(|out| out.lines().map(String::from).collect())
    .unwrap_or_default()
}

/// The newest `count` commits of `range`, each as `hash "subject" (author)`:
/// the form the question popups colour.
pub fn commit_lines(repo_path: &Path, range: &str, count: usize) -> Vec<String> {
    checked(
        repo_path,
        &["log", "--format=%h \"%s\" (%an)", &format!("-{count}"), range],
    )
    .map(|out| out.lines().map(String::from).collect())
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::refs::testing::{commit, repo, run as git};

    /// A rebase and a merge that stop on a conflict say which files, can
    /// be aborted back to the commit before, and go on once resolved.
    #[test]
    fn conflict_is_named_aborted_and_continued() {
        let dir = repo("pull-git");
        let head = |dir: &Path| crate::git::ref_hash(dir, "HEAD").unwrap();
        // main and topic both write the same file.
        std::fs::write(dir.join("c.txt"), "main\n").unwrap();
        git(&dir, &["add", "c.txt"]);
        git(&dir, &["commit", "-qm", "main writes c"]);
        git(&dir, &["checkout", "-q", "topic"]);
        std::fs::write(dir.join("c.txt"), "topic\n").unwrap();
        git(&dir, &["add", "c.txt"]);
        git(&dir, &["commit", "-qm", "topic writes c"]);
        let before = head(&dir);
        assert_eq!(subjects(&dir, "topic..main", 1), ["main writes c"]);

        rebase_onto(&dir, "main", false, None).unwrap();
        assert_eq!(crate::git::operation_in_progress(&dir), Some("rebase"));
        assert_eq!(conflict_files(&dir), ["c.txt"]);
        abort_rebase(&dir).unwrap();
        assert_eq!(head(&dir), before);
        assert_eq!(crate::git::operation_in_progress(&dir), None);

        merge_from(&dir, "main").unwrap();
        assert_eq!(crate::git::operation_in_progress(&dir), Some("merge"));
        assert_eq!(conflict_files(&dir), ["c.txt"]);
        abort_merge(&dir).unwrap();
        assert_eq!(head(&dir), before);

        // Resolved and staged: the merge concludes with two parents.
        merge_from(&dir, "main").unwrap();
        std::fs::write(dir.join("c.txt"), "both\n").unwrap();
        git(&dir, &["add", "c.txt"]);
        assert!(conflict_files(&dir).is_empty());
        conclude_merge(&dir).unwrap();
        assert_eq!(crate::git::operation_in_progress(&dir), None);
        assert_eq!(crate::git::count_commits(&dir, &["HEAD^2"]), crate::git::count_commits(&dir, &["main"]));

        // The same through a rebase: back to before, then continued.
        git(&dir, &["reset", "-q", "--hard", &before]);
        rebase_onto(&dir, "main", false, None).unwrap();
        std::fs::write(dir.join("c.txt"), "both\n").unwrap();
        git(&dir, &["add", "c.txt"]);
        continue_rebase(&dir).unwrap();
        assert_eq!(crate::git::operation_in_progress(&dir), None);
        assert!(crate::git::is_ancestor(&dir, "main", "HEAD"));
        // Nothing in the way: neither stops.
        commit(&dir, "free.txt", "no conflict");
        assert_eq!(config_value(&dir, "user.name").as_deref(), Some("Tester"));
        assert_eq!(config_value(&dir, "pull.rebase"), None);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

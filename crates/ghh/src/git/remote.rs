//! Commands that talk to a remote: fetch, push, delete there. Each can
//! take seconds and can want a password, so the app runs them on a
//! background thread (`app/features/remote_actions.rs`), and they are
//! started so that nothing can prompt behind the screen.

use super::{Error, Result};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::SystemTime;

/// A `git` command for the network: no terminal prompt from git, no
/// input, and no controlling terminal — ssh or a credential helper that
/// wants to ask on the terminal fails instead of typing into the TUI.
fn net_git(repo_path: &Path, args: &[&str]) -> Result<String> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(repo_path)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid is async-signal-safe and touches no memory of
        // this process; it only detaches the child from our terminal.
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    let output = command.output()?;
    // git reports what it did on stderr, also when it worked.
    let said = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if output.status.success() {
        Ok(said)
    } else if args.first() == Some(&"push") && said.contains("! [rejected]") {
        Err(Error::PushRejected(last_lines(&said, 3)))
    } else {
        Err(Error::Cli(last_lines(&said, 3)))
    }
}

/// The end of git's message: the cause is in the last lines.
fn last_lines(text: &str, count: usize) -> String {
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    lines[lines.len().saturating_sub(count)..].join(" ")
}

pub fn remotes(repo_path: &Path) -> Vec<String> {
    Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .arg("remote")
        .output()
        .ok()
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

/// `origin/feature/x` → (`origin`, `feature/x`): the longest remote name
/// the ref starts with (a remote name may hold a slash itself).
pub fn split_remote_branch(repo_path: &Path, name: &str) -> Option<(String, String)> {
    remotes(repo_path)
        .into_iter()
        .filter(|remote| {
            name.strip_prefix(remote.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
        })
        .max_by_key(String::len)
        .map(|remote| {
            let branch = name[remote.len() + 1..].to_string();
            (remote, branch)
        })
}

/// The remote a push or a tag delete goes to when nothing says which:
/// the only one, else `origin`.
pub fn default_remote(repo_path: &Path) -> Option<String> {
    let all = remotes(repo_path);
    match all.as_slice() {
        [only] => Some(only.clone()),
        _ => all.into_iter().find(|remote| remote == "origin"),
    }
}

/// When the remotes were last fetched (`FETCH_HEAD`), if ever.
pub fn last_fetch(repo_path: &Path) -> Option<SystemTime> {
    let repo = git2::Repository::discover(repo_path).ok()?;
    std::fs::metadata(repo.path().join("FETCH_HEAD"))
        .ok()?
        .modified()
        .ok()
}

/// Fetch every remote and drop remote-tracking branches whose branch is
/// gone there. Returns what changed, one short line.
pub fn fetch_prune(repo_path: &Path) -> Result<String> {
    let said = net_git(repo_path, &["fetch", "--all", "--prune", "--tags"])?;
    let count = |mark: &str| said.lines().filter(|line| line.contains(mark)).count();
    let (new, pruned) = (count("[new "), count("[deleted]"));
    let updated = said
        .lines()
        .filter(|line| line.contains("..") && line.contains("->"))
        .count();
    Ok(if new + pruned + updated == 0 {
        "nothing new".to_string()
    } else {
        format!("{updated} updated, {new} new, {pruned} pruned")
    })
}

/// Push a local branch to `remote` as `remote_branch`; not forced
/// (`force_push` is its own function, asked about first).
/// `set_upstream`: make the local branch track it (first push).
pub fn push_branch(
    repo_path: &Path,
    remote: &str,
    local: &str,
    remote_branch: &str,
    set_upstream: bool,
) -> Result<()> {
    let refspec = format!("refs/heads/{local}:refs/heads/{remote_branch}");
    let mut args = vec!["push"];
    if set_upstream {
        args.push("--set-upstream");
    }
    args.extend([remote, refspec.as_str()]);
    net_git(repo_path, &args).map(|_| ())
}

/// Fetch one remote, pruning what is gone there.
pub fn fetch_remote(repo_path: &Path, remote: &str) -> Result<()> {
    net_git(repo_path, &["fetch", "--prune", remote]).map(|_| ())
}

/// Push the branch only up to `hash`: `remote_branch` on the remote moves
/// to that commit, the newer local commits stay local. Not forced: git
/// refuses when the remote branch is not under that commit.
/// (`git push <remote> <hash>:refs/heads/<branch>`)
pub fn push_commit(repo_path: &Path, remote: &str, hash: &str, remote_branch: &str) -> Result<()> {
    let refspec = format!("{hash}:refs/heads/{remote_branch}");
    net_git(repo_path, &["push", remote, &refspec]).map(|_| ())
}

/// Force `full_ref` on the remote to `source` (a commit, or a tag
/// object), but only while the remote still holds `expect` there: the
/// commit the user was shown. Somebody pushed in between: refused.
/// (`git push --force-with-lease=<ref>:<expect> <remote> <source>:<ref>`)
pub fn force_push(
    repo_path: &Path,
    remote: &str,
    source: &str,
    full_ref: &str,
    expect: &str,
) -> Result<()> {
    let lease = format!("--force-with-lease={full_ref}:{expect}");
    let refspec = format!("{source}:{full_ref}");
    net_git(repo_path, &["push", &lease, remote, &refspec]).map(|_| ())
}

pub fn push_tag(repo_path: &Path, remote: &str, tag: &str) -> Result<()> {
    let refspec = format!("refs/tags/{tag}");
    net_git(repo_path, &["push", remote, &refspec]).map(|_| ())
}

/// Delete `full_ref` (`refs/heads/x`, `refs/tags/v1`) on the remote.
pub fn delete_on_remote(repo_path: &Path, remote: &str, full_ref: &str) -> Result<()> {
    net_git(repo_path, &["push", remote, "--delete", full_ref]).map(|_| ())
}

/// Put `object` back on the remote as `full_ref`: the reverse of
/// `delete_on_remote`, possible while the object is still here.
pub fn push_object(repo_path: &Path, remote: &str, object: &str, full_ref: &str) -> Result<()> {
    let refspec = format!("{object}:{full_ref}");
    net_git(repo_path, &["push", remote, &refspec]).map(|_| ())
}

/// What `full_ref` holds on the remote right now (asks the remote).
pub fn remote_object(repo_path: &Path, remote: &str, full_ref: &str) -> Result<Option<String>> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(repo_path)
        .args(["ls-remote", remote, full_ref])
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null());
    let output = command.output()?;
    if !output.status.success() {
        return Err(Error::Cli(last_lines(
            &String::from_utf8_lossy(&output.stderr),
            3,
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .next()
        .map(String::from))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::refs::testing::{repo, run};
    use crate::git::{list_refs, ref_hash, tag_object, upstream_of};

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn remote_names_are_split_from_branch_names() {
        let dir = repo("remote-split");
        assert_eq!(remotes(&dir), ["origin"]);
        assert_eq!(default_remote(&dir).as_deref(), Some("origin"));
        assert_eq!(
            split_remote_branch(&dir, "origin/feature/x"),
            Some(("origin".into(), "feature/x".into()))
        );
        assert_eq!(split_remote_branch(&dir, "elsewhere/x"), None);
        assert_eq!(split_remote_branch(&dir, "origin"), None);
        cleanup(&dir);
    }

    #[test]
    fn push_fetch_and_delete_on_the_remote() {
        let dir = repo("remote-actions");
        let origin = dir.parent().unwrap().join("origin.git");
        let on_origin = |full: &str| ref_hash(&origin, full);

        // First push of a branch nobody pushed yet: it tracks afterwards.
        assert_eq!(on_origin("refs/heads/done"), None);
        push_branch(&dir, "origin", "done", "done", true).unwrap();
        assert_eq!(
            on_origin("refs/heads/done"),
            ref_hash(&dir, "refs/heads/done")
        );
        assert_eq!(upstream_of(&dir, "done").as_deref(), Some("origin/done"));

        // topic has one unpushed commit; a plain push brings it over.
        assert_ne!(
            on_origin("refs/heads/topic"),
            ref_hash(&dir, "refs/heads/topic")
        );
        push_branch(&dir, "origin", "topic", "topic", false).unwrap();
        assert_eq!(
            on_origin("refs/heads/topic"),
            ref_hash(&dir, "refs/heads/topic")
        );

        // A push that would need force is refused, and says why.
        run(&dir, &["checkout", "-q", "topic"]);
        run(&dir, &["reset", "-q", "--hard", "HEAD~1"]);
        let refused = push_branch(&dir, "origin", "topic", "topic", false).unwrap_err();
        assert!(!refused.to_string().is_empty());
        assert!(matches!(refused, Error::PushRejected(_)), "{refused:?}");
        // Forced with a lease on what the remote holds: it goes through;
        // with a lease on something else: refused, nothing moved.
        let theirs = on_origin("refs/heads/topic").unwrap();
        let ours = ref_hash(&dir, "refs/heads/topic").unwrap();
        assert!(force_push(&dir, "origin", &ours, "refs/heads/topic", &ours).is_err());
        assert_eq!(on_origin("refs/heads/topic").as_deref(), Some(theirs.as_str()));
        force_push(&dir, "origin", &ours, "refs/heads/topic", &theirs).unwrap();
        assert_eq!(on_origin("refs/heads/topic").as_deref(), Some(ours.as_str()));
        run(&dir, &["checkout", "-q", "main"]);

        // Tags.
        push_tag(&dir, "origin", "v2").unwrap();
        assert_eq!(tag_object(&origin, "v2"), tag_object(&dir, "v2"));
        assert_eq!(
            remote_object(&dir, "origin", "refs/tags/v2").unwrap(),
            tag_object(&dir, "v2")
        );
        assert_eq!(
            remote_object(&dir, "origin", "refs/tags/none").unwrap(),
            None
        );

        // Delete on the remote, then put it back from here.
        let tip = on_origin("refs/heads/done").unwrap();
        delete_on_remote(&dir, "origin", "refs/heads/done").unwrap();
        assert_eq!(on_origin("refs/heads/done"), None);
        push_object(&dir, "origin", &tip, "refs/heads/done").unwrap();
        assert_eq!(on_origin("refs/heads/done"), Some(tip));

        // Something appears on the remote and something goes: fetch sees both.
        run(&origin, &["branch", "from-elsewhere", "main"]);
        run(&origin, &["branch", "-D", "done"]);
        let summary = fetch_prune(&dir).unwrap();
        assert!(
            summary.contains("1 new") && summary.contains("1 pruned"),
            "{summary}"
        );
        let names: Vec<String> = list_refs(&dir)
            .unwrap()
            .into_iter()
            .filter(|entry| entry.group == crate::git::RefGroup::Remote)
            .map(|entry| entry.name)
            .collect();
        assert!(names.contains(&"origin/from-elsewhere".to_string()));
        assert!(!names.contains(&"origin/done".to_string()));
        assert!(last_fetch(&dir).is_some());
        assert_eq!(fetch_prune(&dir).unwrap(), "nothing new");
        cleanup(&dir);
    }

    #[test]
    fn a_remote_that_is_not_there_is_an_error_not_a_prompt() {
        let dir = repo("remote-gone");
        run(
            &dir,
            &["remote", "set-url", "origin", "/nonexistent/ghh-test.git"],
        );
        let error = fetch_prune(&dir).unwrap_err().to_string();
        assert!(!error.is_empty(), "git's reason is passed on");
        cleanup(&dir);
    }
}

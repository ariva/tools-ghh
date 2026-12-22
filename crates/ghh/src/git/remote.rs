//! Commands that talk to a remote: fetch, push, delete there. Each can
//! take seconds and can want a password, so the app runs them on a
//! background thread (`app/features/remote_actions.rs`), and they are
//! started so that nothing can prompt behind the screen.

use super::{Error, Result};
use std::collections::HashMap;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::SystemTime;

/// A `git` command for the network, not yet started: no terminal prompt
/// from git, no input, and no controlling terminal — ssh or a credential
/// helper that wants to ask on the terminal fails instead of typing into
/// the TUI.
fn net_command(repo_path: &Path, args: &[&str]) -> Command {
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
    command
}

/// Run a network `git` command (see `net_command`).
/// Returns what git said on stderr (its progress and summary). A push
/// the remote rejected is `Error::PushRejected`, so that the caller can
/// offer to force it; every other failure is `Error::Cli`.
fn net_git(repo_path: &Path, args: &[&str]) -> Result<String> {
    let output = net_command(repo_path, args).output()?;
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

/// Run a push that is not forced and say whether it created its ref on
/// the remote (`true`), as git itself reports it: with `--porcelain` a
/// line of the result starts with `*` for a new ref, with `!` for one
/// that was refused. Errors as `net_git`.
fn push_created(repo_path: &Path, args: &[&str]) -> Result<bool> {
    let mut all = vec!["push", "--porcelain"];
    all.extend(args);
    let output = net_command(repo_path, &all).output()?;
    let result = String::from_utf8_lossy(&output.stdout);
    if output.status.success() {
        return Ok(result.lines().any(|line| line.starts_with("*\t")));
    }
    // The refused refs are in the result, the reason and git's hints on
    // stderr: the message is both.
    let refused: Vec<&str> = result.lines().filter(|line| line.starts_with("!\t")).collect();
    let said = format!("{}\n{}", refused.join("\n"), String::from_utf8_lossy(&output.stderr));
    match refused.iter().any(|line| line.contains("\t[rejected]")) {
        true => Err(Error::PushRejected(last_lines(&said, 3))),
        false => Err(Error::Cli(last_lines(&said, 3))),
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

/// Names of the configured remotes; empty when there are none or git
/// fails. Local: nothing is asked of a remote.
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
/// the ref starts with (a remote name may hold a slash itself). `None`
/// when no remote of that name is configured.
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
/// the only one, else `origin`. `None` with no remote at all, and with
/// several of which none is `origin`.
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
    // Counted from git's own report, one line per ref: `[new branch]`,
    // `[new tag]`, `[deleted]`, and `a1b2..c3d4  x -> origin/x` for a
    // ref that moved.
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
/// `true`: the remote did not have the branch, the push created it.
pub fn push_branch(
    repo_path: &Path,
    remote: &str,
    local: &str,
    remote_branch: &str,
    set_upstream: bool,
) -> Result<bool> {
    let refspec = format!("refs/heads/{local}:refs/heads/{remote_branch}");
    let mut args = Vec::new();
    if set_upstream {
        args.push("--set-upstream");
    }
    args.extend([remote, refspec.as_str()]);
    push_created(repo_path, &args)
}

/// Fetch one remote, pruning what is gone there.
pub fn fetch_remote(repo_path: &Path, remote: &str) -> Result<()> {
    net_git(repo_path, &["fetch", "--prune", remote]).map(|_| ())
}

/// Push the branch only up to `hash`: `remote_branch` on the remote moves
/// to that commit, the newer local commits stay local. Not forced: git
/// refuses when the remote branch is not under that commit.
/// (`git push <remote> <hash>:refs/heads/<branch>`)
/// `true`: the remote did not have the branch, the push created it.
pub fn push_commit(repo_path: &Path, remote: &str, hash: &str, remote_branch: &str) -> Result<bool> {
    let refspec = format!("{hash}:refs/heads/{remote_branch}");
    push_created(repo_path, &[remote, &refspec])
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

/// Push one tag to `remote`. Not forced: git refuses when the remote has
/// a tag of that name that points elsewhere. `true`: the remote did not
/// have the tag, the push created it.
pub fn push_tag(repo_path: &Path, remote: &str, tag: &str) -> Result<bool> {
    let refspec = format!("refs/tags/{tag}");
    push_created(repo_path, &[remote, &refspec])
}

/// Delete `full_ref` (`refs/heads/x`, `refs/tags/v1`) on the remote.
pub fn delete_on_remote(repo_path: &Path, remote: &str, full_ref: &str) -> Result<()> {
    net_git(repo_path, &["push", remote, "--delete", full_ref]).map(|_| ())
}

/// Delete `full_ref` on the remote, but only while it still holds
/// `expect` there: what a push of ours put there. Somebody pushed in
/// between: refused (`Error::PushRejected`).
/// (`git push --force-with-lease=<ref>:<expect> <remote> :<ref>`)
pub fn delete_on_remote_if(repo_path: &Path, remote: &str, full_ref: &str, expect: &str) -> Result<()> {
    let lease = format!("--force-with-lease={full_ref}:{expect}");
    let refspec = format!(":{full_ref}");
    net_git(repo_path, &["push", &lease, remote, &refspec]).map(|_| ())
}

/// Put `object` back on the remote as `full_ref`: the reverse of
/// `delete_on_remote`, possible while the object is still here.
pub fn push_object(repo_path: &Path, remote: &str, object: &str, full_ref: &str) -> Result<()> {
    let refspec = format!("{object}:{full_ref}");
    net_git(repo_path, &["push", remote, &refspec]).map(|_| ())
}

/// What `full_ref` holds on the remote right now (asks the remote).
/// `Ok(None)`: the remote answered and has no such ref. `Err`: the
/// remote could not be asked, which says nothing about the ref.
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

/// The tags of a remote: tag name → the hashes it stands for there, the
/// object the tag names and, for an annotated tag, the commit it leads
/// to. A local tag is the same as the one on the remote when its commit
/// is one of them.
pub type RemoteTagHashes = HashMap<String, Vec<String>>;

/// Every tag `remote` has (asks the remote, one `git ls-remote --tags`).
/// `Err`: the remote could not be asked, which says nothing about a tag.
pub fn remote_tags(repo_path: &Path, remote: &str) -> Result<RemoteTagHashes> {
    let output = net_command(repo_path, &["ls-remote", "--tags", remote]).output()?;
    if !output.status.success() {
        return Err(Error::Cli(last_lines(
            &String::from_utf8_lossy(&output.stderr),
            3,
        )));
    }
    let mut tags = RemoteTagHashes::new();
    // `<hash>\trefs/tags/v1`, and for an annotated tag a second line
    // `<hash of its commit>\trefs/tags/v1^{}`.
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let Some((hash, name)) = line.split_once('\t') else {
            continue;
        };
        let Some(name) = name.strip_prefix("refs/tags/") else {
            continue;
        };
        let name = name.strip_suffix("^{}").unwrap_or(name);
        tags.entry(name.to_string()).or_default().push(hash.to_string());
    }
    Ok(tags)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::refs::testing::{repo, run};
    use crate::git::{list_refs, ref_hash, tag_object, upstream_of};

    /// Remove the work tree and its origin.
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

    /// The whole round against a bare origin: first push with tracking,
    /// plain push, a rejected push and the forced one with its lease,
    /// tags, delete and put back, and a fetch that sees what is new and
    /// what is gone.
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
        // All tags of the remote in one question: v2 (annotated) with
        // its tag object and its commit, v1 was never pushed.
        let there = remote_tags(&dir, "origin").unwrap();
        assert_eq!(there.keys().collect::<Vec<_>>(), ["v2"]);
        assert_eq!(
            there["v2"],
            [tag_object(&dir, "v2").unwrap(), ref_hash(&dir, "refs/tags/v2").unwrap()]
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

    /// A fetch from a remote that does not exist comes back with git's
    /// reason; it does not wait for input.
    /// git writes the short name of such a ref as `tags/topic` and
    /// `heads/topic`. The list must not: every action is given the name.
    #[test]
    fn a_tag_named_like_a_branch_keeps_its_name_and_is_pushed() {
        let dir = repo("same-name");
        let origin = dir.parent().unwrap().join("origin.git");
        run(&dir, &["tag", "topic", "main"]);

        let refs = list_refs(&dir).unwrap();
        let name = |full: &str| refs.iter().find(|entry| entry.full_name == full).unwrap().name.as_str();
        assert_eq!(name("refs/tags/topic"), "topic");
        assert_eq!(name("refs/heads/topic"), "topic");
        assert_eq!(name("refs/remotes/origin/topic"), "origin/topic");

        assert!(push_tag(&dir, "origin", name("refs/tags/topic")).unwrap());
        assert_eq!(tag_object(&origin, "topic"), ref_hash(&dir, "refs/heads/main"));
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

    /// With several remotes a push without an upstream goes to `origin`;
    /// with one remote to that one; with several and no `origin`, nowhere.
    /// A remote whose name has a slash is still split off whole.
    #[test]
    fn the_default_remote_is_the_only_one_else_origin() {
        let dir = repo("remote-default");
        let url = dir.parent().unwrap().join("origin.git");
        let url = url.to_str().unwrap();
        run(&dir, &["remote", "add", "team", url]);
        // Written into the configuration: newer git (seen with 2.56)
        // refuses in `git remote add` a name that begins with another
        // remote's name and a slash, and repositories made with an older
        // git still have such pairs.
        run(&dir, &["config", "remote.team/fork.url", url]);
        run(&dir, &["config", "remote.team/fork.fetch", "+refs/heads/*:refs/remotes/team/fork/*"]);
        assert_eq!(default_remote(&dir).as_deref(), Some("origin"));
        assert_eq!(
            split_remote_branch(&dir, "team/fork/feature/x"),
            Some(("team/fork".into(), "feature/x".into())),
            "the longest remote name"
        );
        assert_eq!(
            split_remote_branch(&dir, "team/feature/x"),
            Some(("team".into(), "feature/x".into()))
        );
        run(&dir, &["remote", "remove", "origin"]);
        assert_eq!(default_remote(&dir), None, "two, none of them origin");
        run(&dir, &["remote", "remove", "team"]);
        assert_eq!(default_remote(&dir).as_deref(), Some("team/fork"), "the only one");
        run(&dir, &["remote", "remove", "team/fork"]);
        assert_eq!(default_remote(&dir), None);
        assert!(remotes(&dir).is_empty());
        assert_eq!(split_remote_branch(&dir, "origin/main"), None);
        cleanup(&dir);
    }

    /// A push up to a commit moves the remote branch there and no
    /// further, and is refused, not forced, when the remote branch is
    /// not under that commit. A fetch of one remote brings what is new
    /// there and prunes what is gone.
    #[test]
    fn a_commit_is_pushed_without_the_newer_ones() {
        use crate::git::refs::testing::commit;
        let dir = repo("remote-upto");
        let origin = dir.parent().unwrap().join("origin.git");
        let on_origin = |full: &str| ref_hash(&origin, full);
        assert_eq!(last_fetch(&dir), None, "never fetched");
        commit(&dir, "m.txt", "local 1");
        let first = ref_hash(&dir, "HEAD").unwrap();
        commit(&dir, "m.txt", "local 2");
        let tip = ref_hash(&dir, "HEAD").unwrap();

        push_commit(&dir, "origin", &first, "main").unwrap();
        assert_eq!(on_origin("refs/heads/main").as_deref(), Some(first.as_str()));
        assert_eq!(ref_hash(&dir, "refs/heads/main").as_deref(), Some(tip.as_str()), "local untouched");
        assert_eq!(
            ref_hash(&dir, "refs/remotes/origin/main").as_deref(),
            Some(first.as_str()),
            "the remote-tracking branch follows"
        );
        // A new branch on the remote, at a commit.
        push_commit(&dir, "origin", &first, "fresh").unwrap();
        assert_eq!(on_origin("refs/heads/fresh").as_deref(), Some(first.as_str()));

        // Not under what the remote has: refused, nothing moved.
        let other = ref_hash(&dir, "refs/heads/topic").unwrap();
        let refused = push_commit(&dir, "origin", &other, "main").unwrap_err();
        assert!(matches!(refused, Error::PushRejected(_)), "{refused:?}");
        assert_eq!(on_origin("refs/heads/main").as_deref(), Some(first.as_str()));

        run(&origin, &["branch", "from-elsewhere", "main"]);
        run(&origin, &["branch", "-q", "-D", "fresh"]);
        fetch_remote(&dir, "origin").unwrap();
        assert!(ref_hash(&dir, "refs/remotes/origin/from-elsewhere").is_some());
        assert_eq!(ref_hash(&dir, "refs/remotes/origin/fresh"), None, "pruned");
        assert!(last_fetch(&dir).is_some());
        assert!(fetch_remote(&dir, "no-such-remote").is_err());
        cleanup(&dir);
    }

    /// Every command for a remote that cannot be reached ends with git's
    /// message; a push that fails for that reason is not taken for one
    /// that a force-push could help.
    #[test]
    fn an_unreachable_remote_fails_every_command_with_its_reason() {
        let dir = repo("remote-unreachable");
        run(&dir, &["remote", "set-url", "origin", "/nonexistent/ghh-test.git"]);
        let said = |result: Result<()>| result.unwrap_err();
        let push = said(push_branch(&dir, "origin", "topic", "topic", false).map(drop));
        assert!(matches!(push, Error::Cli(_)), "not a rejected push: {push:?}");
        assert!(!push.to_string().is_empty());
        assert!(matches!(said(push_tag(&dir, "origin", "v1").map(drop)), Error::Cli(_)));
        assert!(matches!(said(delete_on_remote(&dir, "origin", "refs/heads/topic")), Error::Cli(_)));
        assert!(matches!(said(fetch_remote(&dir, "origin")), Error::Cli(_)));
        let tip = ref_hash(&dir, "refs/heads/topic").unwrap();
        assert!(matches!(said(push_object(&dir, "origin", &tip, "refs/heads/x")), Error::Cli(_)));
        assert!(matches!(said(force_push(&dir, "origin", &tip, "refs/heads/topic", &tip)), Error::Cli(_)));
        assert!(remote_object(&dir, "origin", "refs/heads/topic").is_err(), "not \"it is not there\"");
        assert!(remote_tags(&dir, "origin").is_err(), "not \"it has no tags\"");
        assert!(ref_hash(&dir, "refs/remotes/origin/topic").is_some(), "what was known stays");
        cleanup(&dir);
    }
}

//! Stash access through the git CLI: list, show (patch + stat), apply/pop/drop,
//! and storing a dropped stash back (what the undo of a drop does).

use crate::git::error::{Error, Result};
use std::path::Path;
use std::process::Command;

/// One stash of the list, as the Stash screen shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct StashEntry {
    /// Reflog selector, e.g. `stash@{0}` — shifts whenever a stash is added or dropped.
    pub name: String,
    /// Stash commit hash — the stable identity.
    pub hash: String,
    /// When the stash was made, `2026-11-25 23:29`, in the time zone it
    /// was made in.
    pub date: String,
    pub author: String,
    /// Short hash of the commit the stash was made on.
    pub base: String,
    /// e.g. `WIP on main: a1b2c3d subject` or `On main: my message`.
    pub message: String,
}

/// The repository has no working tree (`git init --bare`, a mirror):
/// nothing can be stashed, staged or checked out in it.
pub fn is_bare(repo_path: &Path) -> bool {
    git2::Repository::discover(repo_path).is_ok_and(|repo| repo.is_bare())
}

/// Every stash, newest first (`stash@{0}` on top), as git lists them.
pub fn list_stashes(repo_path: &Path) -> Result<Vec<StashEntry>> {
    // Without a working tree `git stash` refuses every command, `list`
    // included ("this operation must be run in a work tree"): such a
    // repository has no stashes, which is an empty list, not an error.
    if is_bare(repo_path) {
        return Ok(Vec::new());
    }
    // No --date here: it would turn %gd into a date instead of the index.
    let out = run(
        repo_path,
        &[
            "stash",
            "list",
            "--format=%gd%x1f%H%x1f%ci%x1f%an%x1f%p%x1f%gs",
        ],
    )?;
    Ok(out
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('\x1f');
            Some(StashEntry {
                name: parts.next()?.to_string(),
                hash: parts.next()?.to_string(),
                // `2026-11-25 23:29:07 +0200` cut to the minute.
                date: parts.next()?.chars().take(16).collect(),
                author: parts.next()?.to_string(),
                // %p lists every parent of the stash commit; the first is
                // the commit the stash was made on (the others hold the
                // index and the untracked files).
                base: parts.next()?.split(' ').next().unwrap_or("").to_string(),
                message: parts.next()?.to_string(),
            })
        })
        .collect())
}

/// Full patch of a stash, untracked files (`stash -u`) included.
pub fn stash_patch(repo_path: &Path, hash: &str) -> Result<String> {
    let patch = run(
        repo_path,
        &["-c", "core.quotePath=false", "stash", "show", "-p", "--include-untracked", hash],
    )?;
    Ok(super::binary::describe_files(
        repo_path,
        patch,
        &super::binary::BinarySides::Revs {
            before: None,
            after: hash.to_string(),
        },
    ))
}

/// `--stat` lines: one per file, then the "N files changed" summary.
pub fn stash_stat(repo_path: &Path, hash: &str) -> Result<String> {
    run(
        repo_path,
        &["-c", "core.quotePath=false", "stash", "show", "--stat", "--include-untracked", hash],
    )
}

/// Apply the stash to the working tree; `pop` also drops it on success.
pub fn stash_apply(repo_path: &Path, entry: &StashEntry, pop: bool) -> Result<()> {
    ensure_unshifted(repo_path, entry)?;
    run(
        repo_path,
        &["stash", if pop { "pop" } else { "apply" }, &entry.name],
    )
    .map(drop)
}

/// Put a dropped stash back into the stash list, while its commit is
/// still in the repository. (`git stash store -m <message> <hash>`)
pub fn stash_store(repo_path: &Path, hash: &str, message: &str) -> Result<()> {
    run(repo_path, &["stash", "store", "-m", message, hash]).map(drop)
}

/// Remove the stash from the list. Its commit stays in the repository
/// until git collects it: `stash_store` puts it back while it is there.
pub fn stash_drop(repo_path: &Path, entry: &StashEntry) -> Result<()> {
    ensure_unshifted(repo_path, entry)?;
    run(repo_path, &["stash", "drop", &entry.name]).map(drop)
}

/// The untracked files a stash holds (it was made with `-u`): path, and
/// the hash of the content. Empty for a stash without any.
pub fn stash_new_files(repo_path: &Path, hash: &str) -> Vec<(String, String)> {
    // The third parent of a stash commit is a commit of the untracked
    // files alone; most stashes have none.
    let Ok(out) = run(repo_path, &["ls-tree", "-r", "-z", &format!("{hash}^3")]) else {
        return Vec::new();
    };
    out.split('\0')
        .filter_map(|record| {
            // `<mode> blob <hash>\t<path>`
            let (meta, path) = record.split_once('\t')?;
            Some((path.to_string(), meta.split(' ').nth(2)?.to_string()))
        })
        .collect()
}

/// After a `stash_apply` without pop: a file of the stash that is no
/// longer as the apply left it, when there is one. `after` is the
/// snapshot taken after the apply (`None`: the tree was as HEAD then),
/// `paths` the tracked files of the stash, `new_files` its untracked ones
/// (`stash_new_files`).
pub fn applied_changed_since(
    repo_path: &Path,
    after: Option<&str>,
    paths: &[String],
    new_files: &[(String, String)],
) -> Option<String> {
    let root = crate::git::worktree_root(repo_path)?;
    // Everything that differs from the snapshot, then the stash's files
    // among it: `git diff` takes no list of paths on its input.
    let differs = run(
        &root,
        &["-c", "core.quotePath=false", "diff", "--name-only", "--no-renames", "-z", after.unwrap_or("HEAD")],
    )
    .unwrap_or_default();
    let of_stash: std::collections::HashSet<&str> = paths.iter().map(String::as_str).collect();
    if let Some(changed) = differs.split('\0').find(|path| of_stash.contains(path)) {
        return Some(changed.to_string());
    }
    // An untracked file is in no snapshot: its content is compared. One
    // that was deleted since is not in the way of anything.
    let there: Vec<&(String, String)> = new_files.iter().filter(|(path, _)| root.join(path).is_file()).collect();
    if there.is_empty() {
        return None;
    }
    // ponytail: the paths go as arguments; a stash with tens of thousands
    // of untracked files needs `--stdin-paths` instead.
    let mut args = vec!["hash-object", "--"];
    args.extend(there.iter().map(|(path, _)| path.as_str()));
    let hashes = run(&root, &args).ok()?;
    (there.iter().zip(hashes.lines()))
        .find(|((_, was), now)| was != now)
        .map(|((path, _), _)| path.clone())
}

/// Take the changes of an applied stash out of the working tree again.
/// The tracked files `paths` are written as `before` has them (the
/// snapshot taken before the apply; `None`: as HEAD), their index entries
/// too; the untracked files the stash brought are deleted. The caller
/// checked `applied_changed_since`: what is overwritten here is what the
/// apply wrote.
pub fn unapply_stash(repo_path: &Path, before: Option<&str>, paths: &[String], new_files: &[String]) -> Result<()> {
    if !paths.is_empty() {
        // The files first: a file the stash added is known to git only
        // through the index, which the second step takes it out of.
        crate::git::restore_worktree(repo_path, Some(before.unwrap_or("HEAD")), paths)?;
        // The second parent of a snapshot is the index of that moment.
        let index = before.map_or("HEAD".to_string(), |before| format!("{before}^2"));
        crate::git::restore_index(repo_path, &index, paths)?;
    }
    let root = crate::git::worktree_root(repo_path).ok_or(Error::NoWorkdir)?;
    for path in new_files {
        match std::fs::remove_file(root.join(path)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}

/// `stash@{n}` is positional: refuse to act if another process shifted the
/// stack since we listed it, or we would pop/drop the wrong stash.
fn ensure_unshifted(repo_path: &Path, entry: &StashEntry) -> Result<()> {
    // What `stash@{n}` is right now; empty when there is no such position
    // any more, which refuses as well.
    let current = run(
        repo_path,
        &["rev-parse", "--verify", "--quiet", &entry.name],
    )
    .unwrap_or_default();
    if current.trim() == entry.hash {
        Ok(())
    } else {
        Err(Error::StashListChanged)
    }
}

/// Run `git -C <repo> <args>` and give back what it printed. When git
/// fails the error is one line, the one that says why: the conflict, else
/// git's `error:` line, else the first thing it said.
fn run(repo_path: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(args)
        .output()?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    if output.status.success() {
        return Ok(stdout);
    }
    // A conflicting apply/pop reports CONFLICT on stdout; other failures on stderr.
    let stderr = String::from_utf8_lossy(&output.stderr);
    let reason = stdout
        .lines()
        .find(|l| l.starts_with("CONFLICT"))
        .or_else(|| stderr.lines().find(|l| l.starts_with("error:")))
        .or_else(|| stderr.lines().find(|l| !l.trim().is_empty()))
        .unwrap_or("git command failed");
    Err(Error::Cli(reason.trim().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run a git command that must succeed.
    fn git(dir: &Path, args: &[&str]) {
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

    /// One stash with a tracked and an untracked file: listed with its
    /// details, shown as patch and stat, applied (it stays), dropped. An
    /// entry whose hash no longer matches its position is refused.
    #[test]
    fn list_show_apply_drop_roundtrip() {
        let dir = std::env::temp_dir().join(format!("ghh-stash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q"]);
        git(&dir, &["config", "user.name", "t"]);
        git(&dir, &["config", "user.email", "t@t"]);
        git(&dir, &["config", "commit.gpgsign", "false"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        git(&dir, &["add", "a.txt"]);
        git(&dir, &["commit", "-qm", "initial"]);
        assert!(list_stashes(&dir).unwrap().is_empty());

        std::fs::write(dir.join("a.txt"), "two\n").unwrap();
        std::fs::write(dir.join("new.txt"), "fresh\n").unwrap();
        git(&dir, &["stash", "push", "-u", "-m", "my stash"]);

        let stashes = list_stashes(&dir).unwrap();
        assert_eq!(stashes.len(), 1);
        let entry = &stashes[0];
        assert_eq!(entry.name, "stash@{0}");
        assert!(entry.message.ends_with("my stash"), "{entry:?}");
        assert_eq!((entry.hash.len(), entry.author.as_str()), (40, "t"));
        assert!(
            !entry.base.is_empty() && entry.date.len() == 16,
            "{entry:?}"
        );

        let patch = stash_patch(&dir, &entry.hash).unwrap();
        assert!(
            patch.contains("+two") && patch.contains("new.txt"),
            "{patch}"
        );
        assert!(
            stash_stat(&dir, &entry.hash)
                .unwrap()
                .contains("2 files changed")
        );

        // Apply keeps the stash; a stale entry (shifted stack) is refused.
        stash_apply(&dir, entry, false).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "two\n");
        let stale = StashEntry {
            hash: "0".repeat(40),
            ..entry.clone()
        };
        assert!(
            stash_drop(&dir, &stale)
                .unwrap_err()
                .to_string()
                .contains("reload")
        );
        stash_drop(&dir, entry).unwrap();
        assert!(list_stashes(&dir).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The list is newest first and each stash keeps its own hash while
    /// its `stash@{n}` shifts; a pop applies the stash and removes it,
    /// and only it.
    #[test]
    fn pop_applies_the_named_stash_and_removes_only_that_one() {
        use crate::git::refs::testing::{repo, run};
        let dir = repo("stash-pop-git");
        for n in 1..=2 {
            std::fs::write(dir.join("a.txt"), format!("stash {n}\n")).unwrap();
            run(&dir, &["stash", "push", "-q", "-m", &format!("idea {n}")]);
        }
        let list = list_stashes(&dir).unwrap();
        let names: Vec<&str> = list.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["stash@{0}", "stash@{1}"]);
        assert_eq!(list[0].message, "On main: idea 2", "newest first");
        assert_eq!(list[1].message, "On main: idea 1");
        let head = crate::git::ref_hash(&dir, "HEAD").unwrap();
        assert!(head.starts_with(&list[0].base), "made on HEAD: {}", list[0].base);

        // The older one: it is applied, the newer one moves up and stays.
        stash_apply(&dir, &list[1], true).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "stash 1\n");
        let left = list_stashes(&dir).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!((left[0].name.as_str(), &left[0].hash), ("stash@{0}", &list[0].hash));
        // What was listed before the pop is stale now: refused.
        assert!(matches!(stash_apply(&dir, &list[1], false), Err(Error::StashListChanged)));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A stash that does not apply is not removed by a pop, and the error
    /// is git's reason: the file in the way, or the conflict.
    #[test]
    fn a_pop_that_fails_keeps_the_stash_and_says_why() {
        use crate::git::refs::testing::{commit, repo, run};
        let dir = repo("stash-pop-fails");
        std::fs::write(dir.join("a.txt"), "stashed\n").unwrap();
        run(&dir, &["stash", "push", "-q", "-m", "idea"]);
        let entry = list_stashes(&dir).unwrap().remove(0);

        std::fs::write(dir.join("a.txt"), "in the way\n").unwrap();
        let refused = stash_apply(&dir, &entry, true).unwrap_err().to_string();
        assert!(refused.contains("a.txt") || refused.contains("overwritten"), "{refused}");
        assert_eq!(list_stashes(&dir).unwrap().len(), 1);

        run(&dir, &["checkout", "-q", "--", "a.txt"]);
        commit(&dir, "a.txt", "committed meanwhile");
        let conflict = stash_apply(&dir, &entry, true).unwrap_err().to_string();
        assert!(conflict.starts_with("CONFLICT"), "{conflict}");
        assert!(conflict.contains("a.txt"), "{conflict}");
        assert_eq!(list_stashes(&dir).unwrap().len(), 1, "kept on a conflict");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A dropped stash is stored back while its commit is there: the same
    /// hash, under the message given, as the newest. A hash that is no
    /// stash is refused.
    #[test]
    fn a_dropped_stash_is_stored_back_under_its_message() {
        use crate::git::refs::testing::{repo, run};
        let dir = repo("stash-store");
        std::fs::write(dir.join("a.txt"), "first\n").unwrap();
        std::fs::write(dir.join("new.txt"), "untracked\n").unwrap();
        run(&dir, &["stash", "push", "-q", "-u", "-m", "first idea"]);
        let dropped = list_stashes(&dir).unwrap().remove(0);
        stash_drop(&dir, &dropped).unwrap();
        std::fs::write(dir.join("a.txt"), "second\n").unwrap();
        run(&dir, &["stash", "push", "-q", "-m", "second idea"]);

        stash_store(&dir, &dropped.hash, &dropped.message).unwrap();
        let list = list_stashes(&dir).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].hash, dropped.hash, "back as the newest");
        assert_eq!(list[0].message, "On main: first idea");
        assert_eq!(list[1].message, "On main: second idea");
        // Whole: the untracked file comes back with it.
        stash_apply(&dir, &list[0], true).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("new.txt")).unwrap(), "untracked\n");
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "first\n");

        let head = crate::git::ref_hash(&dir, "HEAD").unwrap();
        assert!(stash_store(&dir, &head, "not a stash").is_err(), "a commit is no stash");
        assert!(stash_store(&dir, &"0".repeat(40), "gone").is_err());
        assert_eq!(list_stashes(&dir).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

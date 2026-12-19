//! Cherry-pick of one commit onto the checked-out branch, and the way
//! through a conflict (continue, abort). Ticket G-0042. The revert of one
//! commit goes the same way (`Operation::Revert`, ticket G-0044).

use super::pull::{checked, conflict_files, run, run_with};
use super::Result;
use std::path::Path;

/// What is done with the one commit: copied here, or taken back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Operation {
    /// `git cherry-pick`. The default: a state file written before
    /// revert existed (G-0042) names no operation.
    #[default]
    Pick,
    /// `git revert`: a new commit that takes the changes of the commit
    /// back. Ticket G-0044.
    Revert,
}

impl Operation {
    /// The git command, also what `operation_in_progress` calls it.
    pub fn verb(self) -> &'static str {
        match self {
            Self::Pick => "cherry-pick",
            Self::Revert => "revert",
        }
    }
}

/// What the copy of a cherry-picked commit carries as committer: the
/// setting `cherry_pick_committer`. Author and message are the source's
/// with each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Committer {
    /// Name, email and date of the source commit: the copy differs from
    /// it only in parent and hash.
    #[default]
    Keep,
    /// The user as committer, with the committer date of the source.
    KeepDate,
    /// What `git cherry-pick` does by itself: the user, now.
    Git,
}

/// Copy the commit `hash` onto the checked-out branch, or revert it
/// there. `Ok` also when it stopped on a conflict or git refused: the
/// caller looks at the repository to see what happened. `Err` only when
/// git could not be run.
pub fn cherry_pick(repo_path: &Path, operation: Operation, hash: &str, committer: Committer) -> Result<String> {
    match operation {
        Operation::Pick => run_with(repo_path, &["cherry-pick", hash], &committer_of(repo_path, hash, committer)),
        // git's own message ("Revert "<subject>""), no editor.
        Operation::Revert => run(repo_path, &["revert", "--no-edit", hash]),
    }
}

/// Go on after the conflicts were resolved and staged.
pub fn continue_pick(repo_path: &Path, operation: Operation, committer: Committer) -> Result<String> {
    let env = match operation {
        // The commit that is being picked.
        Operation::Pick => committer_of(repo_path, "CHERRY_PICK_HEAD", committer),
        Operation::Revert => Vec::new(),
    };
    run_with(repo_path, &[operation.verb(), "--continue"], &env)
}

/// The environment that makes git write the committer of `source` into
/// the next commit, as far as `committer` asks for it. git has no option
/// for this: a cherry-pick keeps the author and takes the committer from
/// the environment. Empty when the commit cannot be read: git's own
/// committer is better than no pick.
fn committer_of(repo_path: &Path, source: &str, committer: Committer) -> Vec<(&'static str, String)> {
    if committer == Committer::Git {
        return Vec::new();
    }
    // `@` before a raw date: git reads it as seconds also when the
    // number is small enough to be taken for a date written in digits.
    let Ok(read) = checked(repo_path, &["show", "-s", "--date=raw", "--format=%cn%n%ce%n@%cd", source]) else {
        return Vec::new();
    };
    let mut lines = read.lines();
    let (name, email, date) = (lines.next(), lines.next(), lines.next());
    let mut env = Vec::new();
    if committer == Committer::Keep {
        env.extend(name.map(|name| ("GIT_COMMITTER_NAME", name.to_string())));
        env.extend(email.map(|email| ("GIT_COMMITTER_EMAIL", email.to_string())));
    }
    env.extend(date.map(|date| ("GIT_COMMITTER_DATE", date.to_string())));
    // git refuses an empty name; a commit that has one is left to git.
    env.retain(|(_, value)| !value.is_empty());
    env
}

/// Back to exactly where the branch was before the cherry-pick or revert.
pub fn abort_pick(repo_path: &Path, operation: Operation) -> Result<()> {
    checked(repo_path, &[operation.verb(), "--abort"]).map(|_| ())
}

/// A commit with a second parent. `false` when git fails.
pub fn is_merge(repo_path: &Path, hash: &str) -> bool {
    checked(
        repo_path,
        &["rev-parse", "--verify", "--quiet", &format!("{hash}^2")],
    )
    .is_ok()
}

/// A cherry-pick stopped with nothing to commit: no file in conflict and
/// nothing staged. The branch already has the changes of the commit.
pub fn pick_is_empty(repo_path: &Path) -> bool {
    conflict_files(repo_path).is_empty()
        && checked(repo_path, &["diff", "--cached", "--quiet"]).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::refs::testing::{commit, repo, run as git};
    use crate::git::{operation_in_progress, ref_hash};

    fn write(dir: &Path, file: &str, content: &str, message: &str) -> String {
        std::fs::write(dir.join(file), content).unwrap();
        git(dir, &["add", file]);
        git(dir, &["commit", "-qm", message]);
        ref_hash(dir, "HEAD").unwrap()
    }

    /// A pick that stops on a conflict says which file, can be aborted
    /// back to the commit before, and goes on once resolved. A pick with
    /// nothing in the way makes one commit.
    #[test]
    fn conflict_is_named_aborted_and_continued() {
        let dir = repo("pick-git");
        write(&dir, "c.txt", "main\n", "main writes c");
        git(&dir, &["checkout", "-q", "topic"]);
        let theirs = write(&dir, "c.txt", "topic\n", "topic writes c");
        let free = write(&dir, "free.txt", "x\n", "topic adds free");
        git(&dir, &["checkout", "-q", "main"]);
        let before = ref_hash(&dir, "HEAD").unwrap();

        cherry_pick(&dir, Operation::Pick, &theirs, Committer::Keep).unwrap();
        assert_eq!(operation_in_progress(&dir), Some("cherry-pick"));
        assert_eq!(conflict_files(&dir), ["c.txt"]);
        assert!(!pick_is_empty(&dir));
        abort_pick(&dir, Operation::Pick).unwrap();
        assert_eq!(ref_hash(&dir, "HEAD").unwrap(), before);
        assert_eq!(operation_in_progress(&dir), None);

        cherry_pick(&dir, Operation::Pick, &theirs, Committer::Keep).unwrap();
        std::fs::write(dir.join("c.txt"), "both\n").unwrap();
        git(&dir, &["add", "c.txt"]);
        continue_pick(&dir, Operation::Pick, Committer::Keep).unwrap();
        assert_eq!(operation_in_progress(&dir), None);
        assert_eq!(crate::git::count_commits(&dir, &[&format!("{before}..HEAD")]), 1);

        cherry_pick(&dir, Operation::Pick, &free, Committer::Keep).unwrap();
        assert_eq!(operation_in_progress(&dir), None);
        assert!(dir.join("free.txt").exists());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// `author|committer` of a commit: name, email and raw date of each.
    fn people(dir: &Path, rev: &str) -> String {
        checked(dir, &["show", "-s", "--date=raw", "--format=%an %ae %ad|%cn %ce %cd", rev])
            .unwrap()
            .trim()
            .to_string()
    }

    /// A commit on `topic` that writes `file`, authored by Ann and
    /// committed by Bob, both long ago. `main` is checked out after it.
    fn commit_of_others(dir: &Path, file: &str, content: &str) -> String {
        git(dir, &["checkout", "-q", "topic"]);
        std::fs::write(dir.join(file), content).unwrap();
        git(dir, &["add", file]);
        let made = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["commit", "-qm", "theirs"])
            .env("GIT_AUTHOR_NAME", "Ann")
            .env("GIT_AUTHOR_EMAIL", "ann@a")
            .env("GIT_AUTHOR_DATE", "@1000000000 +0300")
            .env("GIT_COMMITTER_NAME", "Bob")
            .env("GIT_COMMITTER_EMAIL", "bob@b")
            .env("GIT_COMMITTER_DATE", "@1100000000 -0500")
            .status()
            .unwrap();
        assert!(made.success());
        let hash = ref_hash(dir, "HEAD").unwrap();
        git(dir, &["checkout", "-q", "main"]);
        hash
    }

    /// The copy of a picked commit has the committer and the committer
    /// date of its source, as the setting says; a pick continued after a
    /// conflict too. A revert is a new commit of the user.
    #[test]
    fn the_copy_keeps_the_committer_as_the_setting_says() {
        const ANN: &str = "Ann ann@a 1000000000 +0300";
        let dir = repo("pick-git-committer");
        let before = ref_hash(&dir, "HEAD").unwrap();
        let theirs = commit_of_others(&dir, "free.txt", "x\n");
        assert_eq!(people(&dir, &theirs), format!("{ANN}|Bob bob@b 1100000000 -0500"));

        cherry_pick(&dir, Operation::Pick, &theirs, Committer::Keep).unwrap();
        assert_ne!(ref_hash(&dir, "HEAD").unwrap(), before, "picked");
        assert_eq!(people(&dir, "HEAD"), people(&dir, &theirs));

        git(&dir, &["reset", "-q", "--hard", &before]);
        cherry_pick(&dir, Operation::Pick, &theirs, Committer::KeepDate).unwrap();
        assert_eq!(people(&dir, "HEAD"), format!("{ANN}|Tester t@t 1100000000 -0500"));

        // git's own: the user, now.
        git(&dir, &["reset", "-q", "--hard", &before]);
        cherry_pick(&dir, Operation::Pick, &theirs, Committer::Git).unwrap();
        let plain = people(&dir, "HEAD");
        assert!(plain.starts_with(&format!("{ANN}|Tester t@t ")), "{plain}");
        assert!(!plain.contains("1100000000"), "{plain}");

        // A revert is the user's own commit, whatever the setting.
        cherry_pick(&dir, Operation::Revert, "HEAD", Committer::Keep).unwrap();
        let reverted = people(&dir, "HEAD");
        assert!(reverted.starts_with("Tester t@t "), "{reverted}");
        assert!(reverted.contains("|Tester t@t ") && !reverted.contains("1100000000"), "{reverted}");

        // Stopped on a conflict, resolved, continued: still the source's.
        git(&dir, &["reset", "-q", "--hard", &before]);
        write(&dir, "c.txt", "main\n", "main writes c");
        let clash = commit_of_others(&dir, "c.txt", "topic\n");
        cherry_pick(&dir, Operation::Pick, &clash, Committer::Keep).unwrap();
        assert_eq!(conflict_files(&dir), ["c.txt"]);
        std::fs::write(dir.join("c.txt"), "both\n").unwrap();
        git(&dir, &["add", "c.txt"]);
        continue_pick(&dir, Operation::Pick, Committer::Keep).unwrap();
        assert_eq!(operation_in_progress(&dir), None);
        assert_eq!(people(&dir, "HEAD"), people(&dir, &clash));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The branch already has the changes: git stops with nothing to
    /// commit. A merge is told from a plain commit.
    #[test]
    fn empty_pick_and_merge_are_told() {
        let dir = repo("pick-git-empty");
        commit(&dir, "a.txt", "on main");
        let plain = ref_hash(&dir, "HEAD").unwrap();
        assert!(!is_merge(&dir, &plain));

        // The same commit again: its changes are here already.
        cherry_pick(&dir, Operation::Pick, &plain, Committer::Keep).unwrap();
        assert_eq!(operation_in_progress(&dir), Some("cherry-pick"));
        assert!(pick_is_empty(&dir));
        abort_pick(&dir, Operation::Pick).unwrap();
        assert_eq!(ref_hash(&dir, "HEAD").unwrap(), plain);

        git(&dir, &["merge", "-q", "--no-ff", "--no-edit", "topic"]);
        let merge = ref_hash(&dir, "HEAD").unwrap();
        assert!(is_merge(&dir, &merge));
        git(&dir, &["reset", "-q", "--hard", &plain]);
        // Refused, nothing started.
        cherry_pick(&dir, Operation::Pick, &merge, Committer::Keep).unwrap();
        assert_eq!(operation_in_progress(&dir), None);
        assert_eq!(ref_hash(&dir, "HEAD").unwrap(), plain);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A revert makes one commit that takes the changes back; stops on a
    /// conflict that can be aborted; says "nothing to commit" and starts
    /// nothing when the changes are gone already; refuses a merge.
    #[test]
    fn revert_applies_conflicts_and_refuses() {
        use Operation::Revert;
        let dir = repo("revert-git");
        let first = write(&dir, "c.txt", "one\n", "c one");
        let free = write(&dir, "free.txt", "x\n", "adds free");
        write(&dir, "c.txt", "two\n", "c two");
        let before = ref_hash(&dir, "HEAD").unwrap();

        // Later commits changed the same lines.
        cherry_pick(&dir, Revert, &first, Committer::Keep).unwrap();
        assert_eq!(operation_in_progress(&dir), Some("revert"));
        assert_eq!(conflict_files(&dir), ["c.txt"]);
        abort_pick(&dir, Revert).unwrap();
        assert_eq!(ref_hash(&dir, "HEAD").unwrap(), before);
        assert_eq!(operation_in_progress(&dir), None);

        cherry_pick(&dir, Revert, &free, Committer::Keep).unwrap();
        assert_eq!(operation_in_progress(&dir), None);
        assert!(!dir.join("free.txt").exists());
        assert_eq!(crate::git::count_commits(&dir, &[&format!("{before}..HEAD")]), 1);
        let reverted = ref_hash(&dir, "HEAD").unwrap();

        // Once more: nothing is left to take back, nothing is started.
        let said = cherry_pick(&dir, Revert, &free, Committer::Keep).unwrap();
        assert!(said.contains("nothing to commit"), "{said}");
        assert_eq!(operation_in_progress(&dir), None);
        assert_eq!(ref_hash(&dir, "HEAD").unwrap(), reverted);

        // The same conflict, resolved and continued: no editor is asked.
        cherry_pick(&dir, Revert, &first, Committer::Keep).unwrap();
        std::fs::write(dir.join("c.txt"), "kept\n").unwrap();
        git(&dir, &["add", "c.txt"]);
        continue_pick(&dir, Revert, Committer::Keep).unwrap();
        assert_eq!(operation_in_progress(&dir), None);
        assert_eq!(crate::git::count_commits(&dir, &[&format!("{reverted}..HEAD")]), 1);

        git(&dir, &["merge", "-q", "--no-ff", "--no-edit", "topic"]);
        let merge = ref_hash(&dir, "HEAD").unwrap();
        let said = cherry_pick(&dir, Revert, &merge, Committer::Keep).unwrap();
        assert!(said.contains("is a merge"), "{said}");
        assert_eq!(operation_in_progress(&dir), None);
        assert_eq!(ref_hash(&dir, "HEAD").unwrap(), merge);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

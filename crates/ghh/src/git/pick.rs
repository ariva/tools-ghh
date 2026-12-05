//! Cherry-pick of one commit onto the checked-out branch, and the way
//! through a conflict (continue, abort). Ticket G-0042.

use super::pull::{checked, conflict_files, run};
use super::Result;
use std::path::Path;

/// Copy the commit `hash` onto the checked-out branch. `Ok` also when it
/// stopped on a conflict or git refused: the caller looks at the
/// repository to see what happened. `Err` only when git could not be run.
pub fn cherry_pick(repo_path: &Path, hash: &str) -> Result<String> {
    run(repo_path, &["cherry-pick", hash])
}

/// Go on after the conflicts were resolved and staged.
pub fn continue_pick(repo_path: &Path) -> Result<String> {
    run(repo_path, &["cherry-pick", "--continue"])
}

/// Back to exactly where the branch was before the cherry-pick.
pub fn abort_pick(repo_path: &Path) -> Result<()> {
    checked(repo_path, &["cherry-pick", "--abort"]).map(|_| ())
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

        cherry_pick(&dir, &theirs).unwrap();
        assert_eq!(operation_in_progress(&dir), Some("cherry-pick"));
        assert_eq!(conflict_files(&dir), ["c.txt"]);
        assert!(!pick_is_empty(&dir));
        abort_pick(&dir).unwrap();
        assert_eq!(ref_hash(&dir, "HEAD").unwrap(), before);
        assert_eq!(operation_in_progress(&dir), None);

        cherry_pick(&dir, &theirs).unwrap();
        std::fs::write(dir.join("c.txt"), "both\n").unwrap();
        git(&dir, &["add", "c.txt"]);
        continue_pick(&dir).unwrap();
        assert_eq!(operation_in_progress(&dir), None);
        assert_eq!(crate::git::count_commits(&dir, &[&format!("{before}..HEAD")]), 1);

        cherry_pick(&dir, &free).unwrap();
        assert_eq!(operation_in_progress(&dir), None);
        assert!(dir.join("free.txt").exists());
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
        cherry_pick(&dir, &plain).unwrap();
        assert_eq!(operation_in_progress(&dir), Some("cherry-pick"));
        assert!(pick_is_empty(&dir));
        abort_pick(&dir).unwrap();
        assert_eq!(ref_hash(&dir, "HEAD").unwrap(), plain);

        git(&dir, &["merge", "-q", "--no-ff", "--no-edit", "topic"]);
        let merge = ref_hash(&dir, "HEAD").unwrap();
        assert!(is_merge(&dir, &merge));
        git(&dir, &["reset", "-q", "--hard", &plain]);
        // Refused, nothing started.
        cherry_pick(&dir, &merge).unwrap();
        assert_eq!(operation_in_progress(&dir), None);
        assert_eq!(ref_hash(&dir, "HEAD").unwrap(), plain);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

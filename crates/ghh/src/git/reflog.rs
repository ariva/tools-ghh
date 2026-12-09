//! The reflog of a ref through the git CLI: where HEAD or a branch has
//! been, and which of those commits no ref reaches any more.

use crate::git::error::{Error, Result};
use std::collections::HashSet;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// The newest entries read; older ones are not shown.
pub const REFLOG_LIMIT: usize = 1000;

/// One move of a ref, as the Reflog view shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReflogEntry {
    /// `HEAD@{3}`: shifts with every new entry.
    pub selector: String,
    /// When the ref moved, `2026-11-25 23:29` in local time.
    pub date: String,
    /// Who moved it.
    pub who: String,
    /// What moved it: `commit`, `commit (amend)`, `checkout`, `reset`,
    /// `rebase (finish)`. Empty when git wrote no kind.
    pub kind: String,
    /// The rest of git's line: `moving from topic to main`.
    pub text: String,
    /// The commit the ref was put on.
    pub hash: String,
    /// Subject of that commit.
    pub subject: String,
    /// The commit the ref was on before; `None` for the oldest entry read.
    pub previous: Option<String>,
}

impl ReflogEntry {
    /// The first 7 characters of the hash.
    pub fn short_hash(&self) -> &str {
        &self.hash[..7.min(self.hash.len())]
    }

    /// For `checkout: moving from A to B`: `(A, B)`.
    pub fn checkout(&self) -> Option<(&str, &str)> {
        if self.kind != "checkout" {
            return None;
        }
        self.text.strip_prefix("moving from ")?.split_once(" to ")
    }
}

/// The newest `limit` entries of the reflog of `ref_name` (`HEAD`, a
/// branch, `refs/stash`), newest first. Empty for a ref that has no
/// reflog or does not exist: a bare repository keeps none by default.
pub fn reflog_entries(repo_path: &Path, ref_name: &str, limit: usize) -> Result<Vec<ReflogEntry>> {
    // A ref that is not there is an error for `git reflog`; here it is a
    // ref without entries.
    if super::ref_hash(repo_path, ref_name).is_none() {
        return Ok(Vec::new());
    }
    // With --date the selector holds the time in place of the number:
    // the number is the position of the line.
    let out = super::refs::git(
        repo_path,
        &[
            "reflog",
            "show",
            "-n",
            &limit.to_string(),
            "--date=format-local:%Y-%m-%d %H:%M",
            "--format=%H%x1f%gd%x1f%gn%x1f%gs%x1f%s",
            ref_name,
            "--",
        ],
    )?;
    let name = ref_name.strip_prefix("refs/heads/").unwrap_or(ref_name);
    let mut entries: Vec<ReflogEntry> = out
        .lines()
        .enumerate()
        .filter_map(|(index, line)| {
            let fields: Vec<&str> = line.split('\x1f').collect();
            let [hash, selector, who, said, subject] = fields[..] else {
                return None;
            };
            let date = selector.split_once("@{").map_or("", |(_, date)| date.trim_end_matches('}'));
            let (kind, text) = said.split_once(": ").unwrap_or(("", said));
            Some(ReflogEntry {
                selector: format!("{name}@{{{index}}}"),
                date: date.to_string(),
                who: who.to_string(),
                kind: kind.to_string(),
                text: text.to_string(),
                hash: hash.to_string(),
                subject: subject.to_string(),
                previous: None,
            })
        })
        .collect();
    for index in 1..entries.len() {
        entries[index - 1].previous = Some(entries[index].hash.clone());
    }
    Ok(entries)
}

/// Those of `hashes` that no branch, tag, stash or other ref reaches, and
/// HEAD does not either: commits only a reflog still keeps.
pub fn lost_commits(repo_path: &Path, hashes: &[String]) -> Result<HashSet<String>> {
    if hashes.is_empty() {
        return Ok(HashSet::new());
    }
    // The hashes come first and count as wanted; what follows `--not`
    // is left out with everything under it. Only what no ref reaches is
    // walked, so this stays quick in a big repository.
    let mut child = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["rev-list", "--stdin", "--not", "--all", "HEAD"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // Written from a thread of its own: git starts to answer while it
    // still reads, and a full pipe would stop both sides.
    let mut stdin = child.stdin.take().ok_or(Error::NoRevListOutput)?;
    let input = hashes.join("\n") + "\n";
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let output = child.wait_with_output()?;
    let _ = writer.join();
    if !output.status.success() {
        return Err(Error::Cli(String::from_utf8_lossy(&output.stderr).trim().to_string()));
    }
    let wanted: HashSet<&str> = hashes.iter().map(String::as_str).collect();
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|hash| wanted.contains(hash))
        .map(String::from)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::refs::testing::{commit, repo, run};

    /// The scratch history of the ticket on top of the test repository:
    /// a commit on a new branch `gone`, back to main, an amend, a reset,
    /// the branch deleted.
    fn history(name: &str) -> std::path::PathBuf {
        let dir = repo(name);
        run(&dir, &["checkout", "-q", "-b", "gone"]);
        commit(&dir, "g.txt", "gone work");
        run(&dir, &["checkout", "-q", "main"]);
        commit(&dir, "m.txt", "main work");
        run(&dir, &["commit", "-q", "--amend", "-m", "main work, amended"]);
        run(&dir, &["reset", "-q", "--hard", "HEAD~1"]);
        run(&dir, &["branch", "-q", "-D", "gone"]);
        dir
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn entries_are_read_newest_first_with_kind_text_and_the_commit_before() {
        let dir = history("reflog-entries");
        let entries = reflog_entries(&dir, "HEAD", REFLOG_LIMIT).unwrap();
        let said: Vec<(&str, &str, &str)> =
            entries.iter().take(5).map(|e| (e.selector.as_str(), e.kind.as_str(), e.text.as_str())).collect();
        assert_eq!(
            said,
            [
                ("HEAD@{0}", "reset", "moving to HEAD~1"),
                ("HEAD@{1}", "commit (amend)", "main work, amended"),
                ("HEAD@{2}", "commit", "main work"),
                ("HEAD@{3}", "checkout", "moving from gone to main"),
                ("HEAD@{4}", "commit", "gone work"),
            ]
        );
        assert_eq!(entries[1].subject, "main work, amended");
        assert_eq!(entries[0].previous.as_deref(), Some(entries[1].hash.as_str()));
        assert_eq!(entries.last().unwrap().previous, None);
        assert_eq!(entries[3].checkout(), Some(("gone", "main")));
        assert_eq!(entries[0].checkout(), None);
        assert_eq!(entries[0].who, "Tester");
        // `2026-12-07 21:54`
        assert_eq!(entries[0].date.len(), 16, "{}", entries[0].date);
        assert_eq!(reflog_entries(&dir, "HEAD", 2).unwrap().len(), 2);

        // A branch has only what moved it: no checkouts.
        let main = reflog_entries(&dir, "refs/heads/main", REFLOG_LIMIT).unwrap();
        assert_eq!(main[0].selector, "main@{0}");
        assert!(main.iter().all(|entry| entry.kind != "checkout"));
        cleanup(&dir);
    }

    #[test]
    fn commits_no_ref_reaches_are_lost() {
        let dir = history("reflog-lost");
        let entries = reflog_entries(&dir, "HEAD", REFLOG_LIMIT).unwrap();
        let hashes: Vec<String> = entries.iter().map(|entry| entry.hash.clone()).collect();
        let lost = lost_commits(&dir, &hashes).unwrap();
        let subjects: HashSet<&str> =
            entries.iter().filter(|entry| lost.contains(&entry.hash)).map(|entry| entry.subject.as_str()).collect();
        assert_eq!(subjects, HashSet::from(["main work, amended", "main work", "gone work"]));

        // A detached HEAD keeps its commit.
        run(&dir, &["checkout", "-q", "--detach", &entries[4].hash]);
        let lost = lost_commits(&dir, &hashes).unwrap();
        assert!(!lost.contains(&entries[4].hash));
        assert!(lost_commits(&dir, &[]).unwrap().is_empty());
        cleanup(&dir);
    }

    #[test]
    fn a_ref_without_a_reflog_has_no_entries() {
        let dir = history("reflog-none");
        assert!(reflog_entries(&dir, "refs/heads/nope", REFLOG_LIMIT).unwrap().is_empty());
        assert!(reflog_entries(&dir, "refs/stash", REFLOG_LIMIT).unwrap().is_empty());
        // The bare origin keeps no reflog.
        let origin = dir.parent().unwrap().join("origin.git");
        assert!(reflog_entries(&origin, "HEAD", REFLOG_LIMIT).unwrap().is_empty());
        cleanup(&dir);
    }
}

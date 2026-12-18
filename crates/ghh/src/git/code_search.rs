//! Search by code: which commits add or remove a text (`git log -S`).
//!
//! git has to read every file a commit changed for it, which takes one
//! process minutes on a large repository. The commits are known already,
//! so they are dealt out in chunks to several `git` processes.

use crate::git::{Error, Result};
use std::collections::{BTreeMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// Commits one `git` process looks at. Small enough that the first
/// matches and a stop come within about a second, large enough that
/// starting the process does not count.
const CHUNK: usize = 500;

/// No more `git` processes than this at a time: past it they wait for
/// each other, and each has its own memory.
const MOST_WORKERS: usize = 8;

/// A code search over a list of commits that runs beside the caller.
/// Dropping the value stops it.
pub struct CodeSearch {
    /// What each chunk gave, in the order they were done.
    rx: Receiver<(usize, Result<Vec<String>>)>,
    stop: Arc<AtomicBool>,
    /// Commits looked at so far.
    looked_at: Arc<AtomicUsize>,
    total: usize,
    /// Chunks done before one in front of them: matches are handed on in
    /// the order of the list, so that the first one is the newest.
    early: BTreeMap<usize, Vec<String>>,
    /// The chunk to hand on next.
    next: usize,
    chunks: usize,
}

impl CodeSearch {
    /// Look for `text`, upper and lower case as typed, in what `commits`
    /// changed. A merge changes nothing of its own here: git skips it.
    pub fn start(repo_path: &Path, commits: Vec<git2::Oid>, text: &str) -> Self {
        let total = commits.len();
        let chunks = total.div_ceil(CHUNK);
        // Half the cores at most: the machine stays usable meanwhile.
        let cores = std::thread::available_parallelism().map_or(2, |cores| cores.get());
        let workers = (cores / 2).clamp(1, MOST_WORKERS).min(chunks);
        let (tx, rx) = channel();
        let (stop, looked_at) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)));
        let taken = Arc::new(AtomicUsize::new(0));
        let commits = Arc::new(commits);
        for _ in 0..workers {
            let (tx, stop, looked_at) = (tx.clone(), Arc::clone(&stop), Arc::clone(&looked_at));
            let (taken, commits) = (Arc::clone(&taken), Arc::clone(&commits));
            let (repo_path, text): (PathBuf, String) = (repo_path.into(), text.into());
            // ponytail: a stop waits for the chunk each git is on (about
            // a second, nobody waits for it); kill the processes if a
            // chunk is ever slow enough to be noticed.
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let chunk = taken.fetch_add(1, Ordering::Relaxed);
                    let Some(part) = commits.chunks(CHUNK).nth(chunk) else {
                        return;
                    };
                    let found = commits_changing(&repo_path, part, &text);
                    looked_at.fetch_add(part.len(), Ordering::Relaxed);
                    if tx.send((chunk, found)).is_err() {
                        return;
                    }
                }
            });
        }
        Self { rx, stop, looked_at, total, early: BTreeMap::new(), next: 0, chunks }
    }

    /// How many commits were looked at, and of how many.
    pub fn progress(&self) -> (usize, usize) {
        (self.looked_at.load(Ordering::Relaxed), self.total)
    }

    /// What has come since the last call: hashes in the order of the
    /// list, and, once the search is over, how it ended (`None` while it
    /// still runs). Asked again after the end, it says so again.
    pub fn take(&mut self) -> (Vec<String>, Option<Result<()>>) {
        let mut found = Vec::new();
        loop {
            if self.next == self.chunks {
                return (found, Some(Ok(())));
            }
            match self.rx.try_recv() {
                Ok((chunk, Ok(hashes))) => self.put(chunk, hashes, &mut found),
                Ok((_, Err(err))) => return (found, Some(Err(err))),
                Err(TryRecvError::Empty) => return (found, None),
                Err(TryRecvError::Disconnected) => return (found, Some(Err(gone()))),
            }
        }
    }

    /// Wait for the end: every commit found.
    pub fn wait(mut self) -> Result<HashSet<String>> {
        let mut found = Vec::new();
        while self.next < self.chunks {
            let (chunk, hashes) = self.rx.recv().map_err(|_| gone())?;
            self.put(chunk, hashes?, &mut found);
        }
        Ok(found.into_iter().collect())
    }

    /// A chunk is done: it and those waiting right behind it go to `found`.
    fn put(&mut self, chunk: usize, hashes: Vec<String>, found: &mut Vec<String>) {
        self.early.insert(chunk, hashes);
        while let Some(hashes) = self.early.remove(&self.next) {
            found.extend(hashes);
            self.next += 1;
        }
    }
}

impl Drop for CodeSearch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// The workers are gone and not every chunk was done.
fn gone() -> Error {
    Error::command("git code search", b"ended without a result")
}

/// Those of `commits` that add or remove `text`, in the same order.
fn commits_changing(repo_path: &Path, commits: &[git2::Oid], text: &str) -> Result<Vec<String>> {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        // The check of a signature would be printed between the hashes.
        .args(["-c", "log.showSignature=false", "log"])
        .args(["--no-walk=unsorted", "--stdin", "--format=%H"])
        .args(pickaxe(text))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        let asked: String = commits.iter().map(|commit| format!("{commit}\n")).collect();
        // A git that gave up says why below.
        let _ = stdin.write_all(asked.as_bytes());
    }
    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Err(Error::command("git code search", &output.stderr));
    }
    Ok(String::from_utf8_lossy(&output.stdout).lines().map(str::to_owned).collect())
}

/// The options of `git log` for the commits that change how often `text`
/// is in a file. Renames are followed: a file that only moved has no
/// change of its text. The files as they are stored, not as a converter
/// of the user's configuration shows them.
pub(super) fn pickaxe(text: &str) -> [String; 4] {
    // Joined to its option: a text may start with a dash.
    ["-M".into(), "--no-textconv".into(), "--no-ext-diff".into(), format!("-S{text}")]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::refs::testing::{repo, run};
    use crate::git::staging::cli;

    /// Write `text` to `name` and commit it; the hash of the commit.
    fn write(dir: &Path, name: &str, text: &str) -> String {
        std::fs::write(dir.join(name), text).unwrap();
        run(dir, &["add", "-A"]);
        run(dir, &["commit", "-qm", name]);
        head(dir)
    }

    fn head(dir: &Path) -> String {
        cli(dir, &["rev-parse", "HEAD"]).unwrap().trim().to_string()
    }

    /// Every commit of the repository, newest first.
    fn all(dir: &Path) -> Vec<git2::Oid> {
        let hashes = cli(dir, &["rev-list", "--all", "--topo-order"]).unwrap();
        hashes.lines().map(|hash| git2::Oid::from_str(hash).unwrap()).collect()
    }

    fn find(dir: &Path, text: &str) -> HashSet<String> {
        CodeSearch::start(dir, all(dir), text).wait().unwrap()
    }

    fn set(hashes: &[&String]) -> HashSet<String> {
        hashes.iter().map(|hash| hash.to_string()).collect()
    }

    /// Found: the commits that add or remove the text. Not found: one
    /// that moves it inside the file, one that renames the file, a merge.
    #[test]
    fn finds_the_commits_that_add_or_remove_a_text() {
        let dir = repo("code-search");
        let filler = "one\ntwo\nthree\nfour\nfive\nsix\n";
        write(&dir, "a.txt", filler);
        let added = write(&dir, "a.txt", &format!("{filler}let needle = 1;\n"));
        write(&dir, "a.txt", &format!("let needle = 1;\n{filler}"));
        run(&dir, &["mv", "a.txt", "moved.txt"]);
        run(&dir, &["commit", "-qm", "rename"]);
        run(&dir, &["checkout", "-qb", "side"]);
        let side = write(&dir, "c.txt", "a needle here too\n");
        run(&dir, &["checkout", "-q", "-"]);
        let removed = write(&dir, "moved.txt", filler);
        run(&dir, &["merge", "-q", "--no-ff", "-m", "merge", "side"]);

        assert_eq!(find(&dir, "needle"), set(&[&added, &side, &removed]));
        assert_eq!(find(&dir, "let needle"), set(&[&added, &removed]));
        // Upper and lower case count; no pattern: a dot is a dot.
        assert!(find(&dir, "Needle").is_empty());
        assert!(find(&dir, "n.edle").is_empty());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A text that looks like an option and one that is not ASCII.
    #[test]
    fn any_text_is_searched_as_it_is() {
        let dir = repo("code-search-text");
        let dash = write(&dir, "a.txt", "git log --all\n");
        let word = write(&dir, "b.txt", "Žygis 日本語 $HOME \"q\"\n");
        assert_eq!(find(&dir, "--all"), set(&[&dash]));
        assert_eq!(find(&dir, "Žygis 日本"), set(&[&word]));
        assert_eq!(find(&dir, "$HOME \"q\""), set(&[&word]));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Chunks that are done early wait for those in front of them: the
    /// matches come in the order of the list, whole, and the end is said
    /// once all are there, and again when asked again.
    #[test]
    fn matches_come_in_the_order_of_the_list() {
        let dir = repo("code-search-order");
        let first = write(&dir, "a.txt", "needle\n");
        let second = write(&dir, "b.txt", "needle\n");
        // More than one chunk: the two commits over and over.
        let pair = [second.clone(), first.clone()];
        let oids: Vec<git2::Oid> =
            (0..CHUNK * 3).map(|at| git2::Oid::from_str(&pair[at / CHUNK % 2]).unwrap()).collect();
        let mut search = CodeSearch::start(&dir, oids, "needle");
        let mut found = Vec::new();
        loop {
            let (hashes, ended) = search.take();
            found.extend(hashes);
            if let Some(result) = ended {
                result.unwrap();
                break;
            }
            std::thread::yield_now();
        }
        // git names a commit once, however often it is asked for it.
        assert_eq!(found, [second.clone(), first, second]);
        assert_eq!(search.progress(), (CHUNK * 3, CHUNK * 3));
        assert!(matches!(search.take(), (none, Some(Ok(()))) if none.is_empty()));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// No commit to look at is no match, not a wait; a commit git does
    /// not have is an error, not "nothing found".
    #[test]
    fn no_commits_and_a_failing_git() {
        let dir = repo("code-search-ends");
        assert!(CodeSearch::start(&dir, Vec::new(), "x").wait().unwrap().is_empty());
        let unknown = git2::Oid::from_str(&"1".repeat(40)).unwrap();
        assert!(CodeSearch::start(&dir, vec![unknown], "x").wait().is_err());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

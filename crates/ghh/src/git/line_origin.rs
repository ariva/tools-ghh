//! Where a line of a file comes from: the commit that changed it last,
//! seen from before another change. `git blame` of the one line.

use super::{Error, Result};
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};

/// The state of the file the line is looked up in: the old side of a diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Before {
    /// The first parent of this commit: what the diff of a commit shows.
    Commit(String),
    /// This commit itself. For a file that is new in it: it can be one
    /// with another name before, which the diff of ghh does not say.
    Renamed(String),
    /// The last commit: the old side of what is staged.
    Head,
    /// The index: the old side of what is not staged.
    Index,
}

/// The commit that wrote a line, and where the line is in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineOrigin {
    pub hash: String,
    /// The file as it was named in that commit.
    pub path: String,
    pub line: usize,
}

/// `git blame` running beside the caller: it needs seconds for a large
/// file with a long history. Dropping the value stops git.
pub struct LineOriginSearch {
    /// Shared with the reading thread, so that dropping can reach it.
    child: Arc<Mutex<Child>>,
    rx: Receiver<Result<Option<LineOrigin>>>,
}

impl LineOriginSearch {
    /// Start git for line `line` (from 1) of `path`, named from the root
    /// of the repository, as both are in `before`.
    pub fn start(repo_path: &Path, before: &Before, path: &str, line: usize) -> Result<Self> {
        // blame takes a path from the folder it runs in, not a pathspec.
        let repo = git2::Repository::discover(repo_path)?;
        let root = repo.workdir().unwrap_or(repo.path()).to_path_buf();
        let git = || {
            let mut command = Command::new("git");
            command.arg("-C").arg(&root).args(["-c", "core.quotePath=false"]).stdin(Stdio::null());
            command
        };
        let mut blame = git();
        blame.args(["blame", "--porcelain", "-L", &format!("{line},{line}")]);
        // blame cannot read the index: it gets the file from there as if
        // it were the one in the working tree.
        let mut staged = None;
        match before {
            Before::Commit(hash) => blame.arg(format!("{hash}^")),
            Before::Renamed(hash) => blame.arg(hash),
            Before::Head => blame.arg("HEAD"),
            Before::Index => {
                let mut file = git().args(["cat-file", "blob", &format!(":{path}")]).stdout(Stdio::piped()).spawn()?;
                if let Some(content) = file.stdout.take() {
                    blame.stdin(content);
                }
                staged = Some(file);
                blame.args(["--contents", "-"])
            }
        };
        blame.args(["--", path]);
        let mut child = blame.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        let child = Arc::new(Mutex::new(child));
        let waited = Arc::clone(&child);
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let (mut out, mut said) = (Vec::new(), Vec::new());
            let read = stdout.map_or(Ok(0), |mut pipe| pipe.read_to_end(&mut out));
            let _ = stderr.map(|mut pipe| pipe.read_to_end(&mut said));
            if let Some(mut file) = staged {
                let _ = file.wait();
            }
            let status = waited.lock().map(|mut child| child.wait());
            let result = match (read, status) {
                (Ok(_), Ok(Ok(status))) if status.success() => Ok(parse(&String::from_utf8_lossy(&out))),
                (Err(err), _) | (_, Ok(Err(err))) => Err(err.into()),
                _ => Err(Error::command("git blame", &said)),
            };
            let _ = tx.send(result);
        });
        Ok(Self { child, rx })
    }

    /// The result, once git is done; `None` while it runs. `Ok(None)`:
    /// the line is in no commit yet.
    pub fn take(&self) -> Option<Result<Option<LineOrigin>>> {
        match self.rx.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(Error::command("git blame", b"ended without a result"))),
        }
    }
}

impl Drop for LineOriginSearch {
    fn drop(&mut self) {
        // The lock is held only while git is on its way out.
        if let Ok(mut child) = self.child.try_lock() {
            let _ = child.kill();
        }
    }
}

/// Reads `git blame --porcelain` of one line: `<hash> <line there>
/// <line here> 1`, then a header a line. The hash of a line that is not
/// committed is all zeros.
fn parse(text: &str) -> Option<LineOrigin> {
    let mut lines = text.lines();
    let mut first = lines.next()?.split(' ');
    let hash = first.next().filter(|hash| hash.bytes().any(|digit| digit != b'0'))?;
    let line = first.next()?.parse().ok()?;
    let path = lines.find_map(|line| line.strip_prefix("filename "))?;
    Some(LineOrigin { hash: hash.to_string(), path: super::plain_name(path).into_owned(), line })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::refs::testing::{repo, run};

    fn origin(dir: &Path, before: Before, path: &str, line: usize) -> Result<Option<LineOrigin>> {
        let search = LineOriginSearch::start(dir, &before, path, line)?;
        loop {
            match search.take() {
                Some(result) => return result,
                None => std::thread::sleep(std::time::Duration::from_millis(2)),
            }
        }
    }

    /// Write `file`, commit it, and give the hash.
    fn commit(dir: &Path, file: &str, text: &str) -> String {
        std::fs::write(dir.join(file), text).unwrap();
        run(dir, &["add", "-A"]);
        run(dir, &["commit", "-qm", "change"]);
        crate::git::head_commit_hash(dir).unwrap()
    }

    #[test]
    fn the_commit_before_is_found_through_changes_and_a_rename() {
        let dir = repo("origin-steps");
        let first = commit(&dir, "old.rs", "one\nlimit = 50\nthree\nfour\nfive\n");
        let second = commit(&dir, "old.rs", "zero\none\nlimit = 100\nthree\nfour\nfive\n");
        run(&dir, &["mv", "old.rs", "new name.rs"]);
        let third = commit(&dir, "new name.rs", "zero\none\nlimit = 200\nthree\nfour\nfive\n");
        let at = |hash: &str, path: &str, line| Some(LineOrigin { hash: hash.into(), path: path.into(), line });
        // The line of the third commit was written by the second …
        assert_eq!(origin(&dir, Before::Commit(third.clone()), "old.rs", 3).unwrap(), at(&second, "old.rs", 3));
        // … and that one before it by the first, a line higher.
        assert_eq!(origin(&dir, Before::Commit(second), "old.rs", 2).unwrap(), at(&first, "old.rs", 2));
        // From the last commit on, also from a folder of the repository.
        std::fs::create_dir(dir.join("sub")).unwrap();
        for from in [dir.clone(), dir.join("sub")] {
            assert_eq!(origin(&from, Before::Head, "new name.rs", 3).unwrap(), at(&third, "new name.rs", 3));
        }
        assert_eq!(origin(&dir, Before::Head, "new name.rs", 4).unwrap(), at(&first, "old.rs", 3));
        // The commit that renamed it, asked about itself.
        assert_eq!(origin(&dir, Before::Renamed(third.clone()), "new name.rs", 4).unwrap(), at(&first, "old.rs", 3));
        // Names git has in quotes, with or without `core.quotePath`.
        #[cfg(unix)]
        for name in ["ąžuolas.rs", "q\"uote.rs"] {
            let hash = commit(&dir, name, "a line\n");
            assert_eq!(origin(&dir, Before::Head, name, 1).unwrap(), at(&hash, name, 1));
        }
        // The root commit has nothing before it; a file that is not there.
        assert!(origin(&dir, Before::Commit(first), "old.rs", 1).is_err());
        assert!(origin(&dir, Before::Head, "nothing.rs", 1).is_err());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The old side of an unstaged change is the index: lines staged above
    /// move the line, and a line that is only staged is in no commit.
    #[test]
    fn the_index_is_read_as_the_state_before_an_unstaged_change() {
        let dir = repo("origin-index");
        let first = commit(&dir, "a.rs", "one\ntwo\nthree\n");
        std::fs::write(dir.join("a.rs"), "staged\none\ntwo\nthree\n").unwrap();
        run(&dir, &["add", "a.rs"]);
        std::fs::write(dir.join("a.rs"), "staged\none\nTWO\nthree\n").unwrap();
        let found = origin(&dir, Before::Index, "a.rs", 3).unwrap().unwrap();
        assert_eq!((found.hash, found.line), (first, 2));
        assert_eq!(origin(&dir, Before::Index, "a.rs", 1).unwrap(), None);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

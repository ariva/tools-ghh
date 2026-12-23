//! Two revisions compared, or a revision and the files on disk: the patch
//! between them, and what is known about the two (`Comparison`).
//!
//! Between two far apart releases git prints gigabytes and works for
//! minutes. So everything here runs beside the caller, the patch is read
//! up to a size, and git is ended when nobody waits for it any more.

use super::binary::{BinarySides, describe_files};
use super::{Error, Result};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::thread;

/// The most of a patch that is read: about 200 000 lines. All of it is
/// kept as lines, searched as one types and cut into files.
const MOST_PATCH: u64 = 8 * 1024 * 1024;

/// Start of the last line of a patch that was not read to its end.
pub const PATCH_CUT: &str = "The patch goes on: only its first ";

/// What is compared with what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comparison {
    /// Full hash of the side the changes start from.
    pub from: String,
    /// Full hash of the other side; `None`: the files on disk.
    pub to: Option<String>,
    /// What `to` did since the two parted (`git diff from...to`), not how
    /// the two differ as they are (`from..to`).
    pub since_parted: bool,
}

/// Something found out about the two sides. Each comes when it is known:
/// the last one takes git seconds between two releases of Linux.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompareFact {
    /// Hash, subject and author of both sides (`commit_summary`).
    Sides { from: Option<String>, to: Option<String> },
    /// Commits only `from` has, and only `to` has.
    Counts { only_from: usize, only_to: usize },
    /// The last commit both have; `None`: they have none in common.
    Parted(Option<String>),
    /// Files that differ, lines added and removed.
    Size { files: usize, added: usize, removed: usize },
}

/// A git command that can be ended from another thread.
#[derive(Default)]
struct Running {
    stopped: bool,
    child: Option<Child>,
}

/// What a thread reads. Dropping it ends the git command behind it.
pub struct Reading<T> {
    rx: Receiver<T>,
    running: Arc<Mutex<Running>>,
}

impl<T: Send + 'static> Reading<T> {
    fn start(work: impl FnOnce(&Mutex<Running>, Sender<T>) + Send + 'static) -> Self {
        let (tx, rx) = channel();
        let running = Arc::new(Mutex::new(Running::default()));
        let theirs = Arc::clone(&running);
        thread::spawn(move || work(&theirs, tx));
        Self { rx, running }
    }

    /// The one answer of `work`, which cannot be ended before it is done.
    pub fn of(work: impl FnOnce() -> T + Send + 'static) -> Self {
        Self::start(move |_, tx| {
            let _ = tx.send(work());
        })
    }

    /// What has come since the last call, without waiting.
    /// `Disconnected`: nothing more will.
    pub fn try_recv(&self) -> std::result::Result<T, TryRecvError> {
        self.rx.try_recv()
    }
}

impl<T> Drop for Reading<T> {
    fn drop(&mut self) {
        // The lock is held for a moment at a time, never while git works.
        if let Ok(mut running) = self.running.lock() {
            running.stopped = true;
            if let Some(child) = running.child.as_mut() {
                let _ = child.kill();
            }
        }
    }
}

/// Run `git <args>` and give back what it printed, at most `most` bytes;
/// `true`: there was more, and git was ended.
fn read_git(running: &Mutex<Running>, repo: &Path, args: &[&str], most: u64) -> Result<(Vec<u8>, bool)> {
    const WHAT: &str = "git";
    let stopped = || Error::command(WHAT, b"stopped");
    let (mut out, mut errors) = {
        let mut running = running.lock().map_err(|_| stopped())?;
        if running.stopped {
            return Err(stopped());
        }
        let child = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["--no-optional-locks", "-c", "core.quotePath=false"])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let child = running.child.insert(child);
        (child.stdout.take().ok_or_else(stopped)?, child.stderr.take().ok_or_else(stopped)?)
    };
    // Read beside the output: git can warn about every file (line ends),
    // and would stand still on a full pipe.
    let said = thread::spawn(move || {
        let mut text = Vec::new();
        let _ = errors.read_to_end(&mut text);
        text
    });
    let mut text = Vec::new();
    // One byte more tells "exactly as much" from "more".
    let read = (&mut out).take(most + 1).read_to_end(&mut text);
    let cut = text.len() as u64 > most;
    let child = running.lock().map_err(|_| stopped())?.child.take();
    let Some(mut child) = child else {
        return Err(stopped());
    };
    if cut || read.is_err() {
        let _ = child.kill();
    }
    drop(out);
    let status = child.wait()?;
    read?;
    if cut {
        text.truncate(most as usize);
    } else if !status.success() {
        return Err(Error::Cli(String::from_utf8_lossy(&said.join().unwrap_or_default()).trim().to_string()));
    }
    Ok((text, cut))
}

impl Comparison {
    /// Tells this comparison from others: `f94d1ff…...87093bc…`.
    pub fn key(&self) -> String {
        let dots = if self.since_parted { "..." } else { ".." };
        format!("{}{dots}{}", self.from, self.to.as_deref().unwrap_or("disk"))
    }

    /// The two sides are one commit: nothing can differ.
    pub fn same_commit(&self) -> bool {
        self.to.as_deref() == Some(self.from.as_str())
    }

    /// The commit the other side stands on: its own, or the one checked
    /// out under the files on disk.
    fn to_commit(&self) -> &str {
        self.to.as_deref().unwrap_or("HEAD")
    }

    /// Commits `to` has and `from` has not, as git takes them.
    pub fn range_of_to(&self) -> String {
        format!("{}..{}", self.from, self.to_commit())
    }

    /// Commits `from` has and `to` has not.
    pub fn range_of_from(&self) -> String {
        format!("{}..{}", self.to_commit(), self.from)
    }

    /// The last commit both sides have.
    fn parted_at(&self, running: &Mutex<Running>, repo: &Path) -> Result<Option<String>> {
        match read_git(running, repo, &["merge-base", &self.from, self.to_commit()], 1024) {
            Ok((hash, _)) => Ok(Some(String::from_utf8_lossy(&hash).trim().to_string())),
            // git says nothing when there is none, and why when it failed.
            Err(Error::Cli(said)) if said.is_empty() => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The commit the patch starts from. An error in words when the two
    /// never parted.
    fn base(&self, running: &Mutex<Running>, repo: &Path) -> Result<String> {
        match self.since_parted {
            false => Ok(self.from.clone()),
            true => (self.parted_at(running, repo)?).ok_or(Error::NothingInCommon),
        }
    }

    /// `git diff` from `base` to the other side, printed as `form` says.
    fn diff_args<'a>(&'a self, form: &'a str, base: &'a str) -> Vec<&'a str> {
        let mut args = vec!["diff", "--no-ext-diff", "--no-color", form, base];
        args.extend(self.to.as_deref());
        args.push("--");
        args
    }

    fn patch_text(&self, running: &Mutex<Running>, repo: &Path, most: u64) -> Result<String> {
        let base = self.base(running, repo)?;
        let (mut bytes, cut) = read_git(running, repo, &self.diff_args("--patch", &base), most)?;
        if cut {
            // Whole lines only.
            let end = bytes.iter().rposition(|byte| *byte == b'\n').map_or(0, |at| at + 1);
            bytes.truncate(end);
        }
        let patch = String::from_utf8_lossy(&bytes).into_owned();
        let sides = match &self.to {
            Some(to) => BinarySides::Revs { before: Some(base), after: to.clone() },
            None => BinarySides::Disk { before: base },
        };
        let mut text = describe_files(repo, patch, &sides);
        if cut {
            text.push_str(&format!("\n{PATCH_CUT}{} are read.\n", super::binary::human_size(most)));
        }
        Ok(text)
    }

    /// Read the patch, as the diff panes show one. What went wrong comes
    /// as lines too.
    pub fn read_patch(&self, repo_path: &Path) -> Reading<Vec<String>> {
        let (this, repo): (Self, PathBuf) = (self.clone(), repo_path.into());
        Reading::start(move |running, tx| {
            let lines = match this.patch_text(running, &repo, MOST_PATCH) {
                Ok(text) => text.lines().map(String::from).collect(),
                Err(error) => vec!["The changes cannot be shown.".into(), error.to_string()],
            };
            let _ = tx.send(lines);
        })
    }

    /// Find out what the Details pane says of the two.
    pub fn read_facts(&self, repo_path: &Path) -> Reading<CompareFact> {
        let (this, repo): (Self, PathBuf) = (self.clone(), repo_path.into());
        Reading::start(move |running, tx| {
            if let Err(error) = this.facts(running, &repo, &tx) {
                tracing::debug!("comparison not finished: {error}");
            }
        })
    }

    fn facts(&self, running: &Mutex<Running>, repo: &Path, tx: &Sender<CompareFact>) -> Result<()> {
        let summary = |rev: &str| super::commit_summary(repo, rev);
        let _ = tx.send(CompareFact::Sides {
            from: summary(&self.from),
            to: summary(self.to_commit()),
        });
        let between = format!("{}...{}", self.from, self.to_commit());
        let (counts, _) = read_git(running, repo, &["rev-list", "--left-right", "--count", &between], 1024)?;
        let counts = String::from_utf8_lossy(&counts).into_owned();
        let mut counts = counts.split_whitespace().filter_map(|count| count.parse().ok());
        if let (Some(only_from), Some(only_to)) = (counts.next(), counts.next()) {
            let _ = tx.send(CompareFact::Counts { only_from, only_to });
        }
        let parted = self.parted_at(running, repo)?;
        let _ = tx.send(CompareFact::Parted(parted.as_deref().and_then(summary)));
        let base = match (self.since_parted, &parted) {
            (false, _) => &self.from,
            (true, Some(parted)) => parted,
            (true, None) => return Ok(()),
        };
        let (size, _) = read_git(running, repo, &self.diff_args("--shortstat", base), 1024)?;
        let (files, added, removed) = short_stat(&String::from_utf8_lossy(&size));
        let _ = tx.send(CompareFact::Size { files, added, removed });
        Ok(())
    }
}

/// Files, lines added and lines removed of ` 2 files changed, 3
/// insertions(+), 1 deletion(-)`. git leaves out what is 0, and prints
/// nothing when nothing differs.
fn short_stat(text: &str) -> (usize, usize, usize) {
    let number_of = |word: &str| {
        (text.split(','))
            .find(|part| part.contains(word))
            .and_then(|part| part.split_whitespace().next()?.parse().ok())
            .unwrap_or(0)
    };
    (number_of("file"), number_of("insertion"), number_of("deletion"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::ref_hash;
    use crate::git::refs::testing::{repo, run};
    #[cfg(unix)]
    use std::time::{Duration, Instant};

    /// `main` got a file after `topic` left it; `topic` has two commits.
    fn parted(name: &str) -> (PathBuf, String, String) {
        let dir = repo(name);
        run(&dir, &["checkout", "-q", "main"]);
        std::fs::write(dir.join("only-main.txt"), "m\n").unwrap();
        run(&dir, &["add", "only-main.txt"]);
        run(&dir, &["commit", "-qm", "main goes on"]);
        let hash = |name: &str| ref_hash(&dir, name).unwrap();
        let (main, topic) = (hash("main"), hash("topic"));
        (dir, main, topic)
    }

    fn patch(dir: &Path, comparison: &Comparison) -> Result<String> {
        comparison.patch_text(&Mutex::default(), dir, MOST_PATCH)
    }

    fn files(patch: &str) -> Vec<&str> {
        (patch.lines())
            .filter_map(|line| line.strip_prefix("diff --git a/")?.split(" b/").next())
            .collect()
    }

    /// Everything the facts reading sends, in its order.
    fn facts(dir: &Path, comparison: &Comparison) -> Vec<CompareFact> {
        let reading = comparison.read_facts(dir);
        reading.rx.iter().collect()
    }

    fn clean(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Since they parted: only what the second did. As they are: also
    /// what the first has and the second lacks, as deleted.
    #[test]
    fn the_two_ways_to_compare_differ_by_what_the_first_side_did() {
        let (dir, main, topic) = parted("compare-ways");
        let since = Comparison { from: main.clone(), to: Some(topic.clone()), since_parted: true };
        let as_is = Comparison { since_parted: false, ..since.clone() };
        let (since_text, as_is_text) = (patch(&dir, &since).unwrap(), patch(&dir, &as_is).unwrap());
        assert_eq!(files(&since_text), ["t.txt"]);
        assert_eq!(files(&as_is_text), ["b.txt", "only-main.txt", "t.txt"]);

        let found = facts(&dir, &since);
        assert_eq!(found[1], CompareFact::Counts { only_from: 2, only_to: 2 });
        assert!(matches!(&found[2], CompareFact::Parted(Some(at)) if at.contains("root")), "{found:?}");
        assert_eq!(found[3], CompareFact::Size { files: 1, added: 1, removed: 0 });
        clean(&dir);
    }

    /// The files on disk: staged or not, what is committed does not hold.
    #[test]
    fn a_commit_is_compared_with_the_files_on_disk() {
        let (dir, main, _) = parted("compare-disk");
        std::fs::write(dir.join("only-main.txt"), "m\nstaged\n").unwrap();
        run(&dir, &["add", "only-main.txt"]);
        std::fs::write(dir.join("only-main.txt"), "m\nstaged\nnot staged\n").unwrap();
        std::fs::write(dir.join("untracked.txt"), "u\n").unwrap();
        let disk = Comparison { from: main, to: None, since_parted: false };
        let text = patch(&dir, &disk).unwrap();
        assert!(text.contains("\n+staged") && text.contains("\n+not staged"), "{text}");
        assert!(!text.contains("untracked"), "git has no copy of it: {text}");
        // The size is that of the file on disk.
        assert!(text.contains("size 2 B \u{2192} 20 B"), "{text}");
        assert_eq!(facts(&dir, &disk)[1], CompareFact::Counts { only_from: 0, only_to: 0 });
        clean(&dir);
    }

    #[test]
    fn one_commit_under_two_names_has_no_changes() {
        let (dir, main, _) = parted("compare-same");
        let same = Comparison { from: main.clone(), to: Some(main), since_parted: true };
        assert!(same.same_commit());
        assert_eq!(patch(&dir, &same).unwrap(), "");
        assert_eq!(facts(&dir, &same)[3], CompareFact::Size { files: 0, added: 0, removed: 0 });
        clean(&dir);
    }

    /// Two histories that never met: said in words, and as they are now
    /// they can still be compared.
    #[test]
    fn without_a_common_commit_it_says_so() {
        let (dir, main, _) = parted("compare-apart");
        run(&dir, &["checkout", "-q", "--orphan", "island"]);
        run(&dir, &["commit", "-qm", "alone"]);
        let island = ref_hash(&dir, "island").unwrap();
        let apart = Comparison { from: main, to: Some(island), since_parted: true };
        assert!(matches!(patch(&dir, &apart), Err(Error::NothingInCommon)));
        assert_eq!(facts(&dir, &apart).last(), Some(&CompareFact::Parted(None)));
        assert!(patch(&dir, &Comparison { since_parted: false, ..apart }).is_ok());
        clean(&dir);
    }

    /// A patch past the limit ends with a whole line and says that there
    /// is more.
    #[test]
    fn a_patch_is_read_up_to_a_size() {
        let (dir, main, _) = parted("compare-cut");
        let long: String = (0..2000).map(|n| format!("line number {n}\n")).collect();
        std::fs::write(dir.join("only-main.txt"), long).unwrap();
        let disk = Comparison { from: main, to: None, since_parted: false };
        let text = disk.patch_text(&Mutex::default(), &dir, 4096).unwrap();
        assert!(text.len() < 5000, "{}", text.len());
        let lines: Vec<&str> = text.lines().collect();
        let [.., last, empty, note] = lines[..] else { panic!() };
        assert!(last.starts_with("+line number "), "{last}");
        assert_eq!((empty, note), ("", "The patch goes on: only its first 4.0 KB are read."));
        assert!(!patch(&dir, &disk).unwrap().contains("goes on"));
        clean(&dir);
    }

    /// Dropped while git works: git is ended and the thread with it.
    #[cfg(unix)]
    #[test]
    fn dropping_a_reading_ends_git() {
        let (dir, ..) = parted("compare-drop");
        // Reading a pipe nobody writes to lasts, as a long diff does.
        let pipe = dir.join("pipe").to_string_lossy().into_owned();
        assert!(Command::new("mkfifo").arg(&pipe).status().unwrap().success());
        let repo = dir.clone();
        let (done_tx, done) = channel();
        let reading: Reading<()> = Reading::start(move |running, _tx| {
            let waiting = read_git(running, &repo, &["hash-object", &pipe], 1024);
            let _ = done_tx.send(waiting.is_err());
        });
        let until = Instant::now() + Duration::from_secs(5);
        while reading.running.lock().unwrap().child.is_none() {
            assert!(Instant::now() < until, "git was not started");
            thread::sleep(Duration::from_millis(5));
        }
        drop(reading);
        assert_eq!(done.recv_timeout(Duration::from_secs(5)), Ok(true));
        clean(&dir);
    }

    #[test]
    fn short_stat_reads_what_git_leaves_out_as_nothing() {
        assert_eq!(short_stat(" 2 files changed, 3 insertions(+), 1 deletion(-)\n"), (2, 3, 1));
        assert_eq!(short_stat(" 1 file changed, 4 deletions(-)\n"), (1, 0, 4));
        assert_eq!(short_stat(""), (0, 0, 0));
    }
}

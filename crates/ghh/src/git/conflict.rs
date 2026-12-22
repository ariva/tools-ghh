//! A file in conflict: its parts (the text both sides share, and each
//! conflict with what either side has there), the names of the sides, and
//! the diffs that explain them.
//!
//! All of it is bytes, not text: the line ends of Windows, a last line
//! without its end and an encoding that is not UTF-8 have to come out as
//! they went in.

use crate::git::pull::checked;
use crate::git::refs::{commit_summary, current_branch, operation_in_progress, short_ref_name};
use crate::git::{Error, Result};
use std::path::{Path, PathBuf};

/// Who a text or a file comes from, as git calls the two. In a rebase
/// `Ours` is the branch the commits are put on, not the own commit:
/// [`Sides`] has the words that say so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Ours,
    Theirs,
}

impl Side {
    pub fn word(self) -> &'static str {
        match self {
            Side::Ours => "ours",
            Side::Theirs => "theirs",
        }
    }

    pub fn other(self) -> Self {
        match self {
            Side::Ours => Side::Theirs,
            Side::Theirs => Side::Ours,
        }
    }

    /// The number of its version in the index (1 is the common one).
    fn stage(self) -> u8 {
        match self {
            Side::Ours => 2,
            Side::Theirs => 3,
        }
    }
}

/// One conflict of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// The block as it is in the file, with its marker lines.
    pub raw: Vec<u8>,
    pub ours: Vec<u8>,
    pub theirs: Vec<u8>,
    /// What the marker lines call the sides (`HEAD`, `1a2b3c4 (subject)`).
    pub labels: (String, String),
}

impl Conflict {
    pub fn side(&self, side: Side) -> &[u8] {
        match side {
            Side::Ours => &self.ours,
            Side::Theirs => &self.theirs,
        }
    }
}

/// A piece of the file, in its order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// Lines without a conflict.
    Text(Vec<u8>),
    Conflict(Conflict),
}

/// What kind of conflict a file is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictKind {
    /// Both sides changed its lines: there are blocks to choose in.
    Lines,
    /// One side deleted the file, the other changed it.
    Deleted(Side),
    /// Both sides deleted it, or moved it to different names.
    DeletedByBoth,
    /// Only one side has a file of this name (it was renamed by one).
    OnlyIn(Side),
    /// Not text, or a link: only a whole side can be taken.
    Whole,
    Submodule,
}

/// The names of the two sides for the screen: `main`, `1a2b3c4 subject`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sides {
    pub ours: String,
    pub theirs: String,
}

impl Sides {
    pub fn name(&self, side: Side) -> &str {
        match side {
            Side::Ours => &self.ours,
            Side::Theirs => &self.theirs,
        }
    }
}

/// `line` is the marker made of seven `sign`s, with or without a name
/// behind it. Returns the name.
fn marker(line: &[u8], sign: u8) -> Option<String> {
    let rest = line.strip_prefix(&[sign; 7])?;
    let rest = rest.strip_suffix(b"\n").unwrap_or(rest);
    let rest = rest.strip_suffix(b"\r").unwrap_or(rest);
    match rest.strip_prefix(b" ") {
        Some(name) => Some(String::from_utf8_lossy(name).trim().to_string()),
        None => rest.is_empty().then(String::new),
    }
}

/// The parts of a file with git's conflict markers (also with the common
/// version between `|||||||` and `=======`, as `merge.conflictStyle`
/// `diff3` writes it). All parts one after the other are `bytes` again.
///
/// Markers that do not pair are refused: a line of the text that looks
/// like one would otherwise put a piece of one side into the other.
fn parse(bytes: &[u8]) -> Result<Vec<Part>> {
    /// Where in a block the line is.
    #[derive(PartialEq)]
    enum At {
        Text,
        Ours,
        Base,
        Theirs,
    }
    let mut parts = Vec::new();
    let mut text = Vec::new();
    let mut block = Conflict { raw: vec![], ours: vec![], theirs: vec![], labels: Default::default() };
    let mut at = At::Text;
    for (number, line) in bytes.split_inclusive(|byte| *byte == b'\n').enumerate() {
        let unclear = || Err(Error::ConflictMarkers(number + 1));
        let is = |sign| marker(line, sign);
        if at != At::Text {
            block.raw.extend_from_slice(line);
        }
        if let Some(label) = is(b'<') {
            if at != At::Text {
                return unclear();
            }
            if !text.is_empty() {
                parts.push(Part::Text(std::mem::take(&mut text)));
            }
            block.raw.extend_from_slice(line);
            block.labels.0 = label;
            at = At::Ours;
        } else if let Some(label) = is(b'>') {
            if at != At::Theirs {
                return unclear();
            }
            block.labels.1 = label;
            let empty = Conflict { raw: vec![], ours: vec![], theirs: vec![], labels: Default::default() };
            parts.push(Part::Conflict(std::mem::replace(&mut block, empty)));
            at = At::Text;
        } else if is(b'|').is_some() && at != At::Text {
            if at != At::Ours {
                return unclear();
            }
            at = At::Base;
        // Outside of a block this is the line under a heading.
        } else if is(b'=').is_some() && at != At::Text {
            if at == At::Theirs {
                return unclear();
            }
            at = At::Theirs;
        } else {
            match at {
                At::Text => text.extend_from_slice(line),
                At::Ours => block.ours.extend_from_slice(line),
                At::Theirs => block.theirs.extend_from_slice(line),
                At::Base => {}
            }
        }
    }
    if at != At::Text {
        return Err(Error::ConflictMarkers(bytes.split(|byte| *byte == b'\n').count()));
    }
    if !text.is_empty() {
        parts.push(Part::Text(text));
    }
    Ok(parts)
}

/// Where the file is on disk. `path` is counted from the top of the
/// working tree.
fn on_disk(repo_path: &Path, path: &str) -> Result<PathBuf> {
    let repo = git2::Repository::discover(repo_path)?;
    Ok(repo.workdir().ok_or(Error::NoWorkdir)?.join(path))
}

/// The file as it is on disk now.
fn read_conflict_file(repo_path: &Path, path: &str) -> Result<Vec<u8>> {
    Ok(std::fs::read(on_disk(repo_path, path)?)?)
}

/// The bytes and the parts of a file in conflict. git ends every side with
/// a line end before the next marker; at the end of the file a side that
/// has none there gets it taken off again.
pub fn load_conflicts(repo_path: &Path, path: &str) -> Result<(Vec<u8>, Vec<Part>)> {
    let bytes = read_conflict_file(repo_path, path)?;
    let mut parts = parse(&bytes)?;
    if let Some(Part::Conflict(last)) = parts.last_mut() {
        for (side, lines) in [(Side::Ours, &mut last.ours), (Side::Theirs, &mut last.theirs)] {
            let version = checked(repo_path, &["cat-file", "-p", &format!(":{}:{path}", side.stage())]);
            if version.is_ok_and(|text| !text.is_empty() && !text.ends_with('\n')) {
                for end in *b"\n\r" {
                    lines.pop_if(|byte| *byte == end);
                }
            }
        }
    }
    Ok((bytes, parts))
}

/// Write the file, with the permissions it has: all of it or nothing, also
/// on a full disk. Refused when it no longer holds `expected`, which is
/// what the caller last read or wrote.
pub fn write_conflict_file(repo_path: &Path, path: &str, expected: &[u8], bytes: &[u8]) -> Result<()> {
    let file = on_disk(repo_path, path)?;
    if std::fs::read(&file)? != expected {
        return Err(Error::ChangedOutside(path.to_string()));
    }
    // Beside the file: a rename works only within one file system.
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let part = file.with_file_name(format!(".{name}.ghh-{}", std::process::id()));
    let written = std::fs::write(&part, bytes)
        .and_then(|()| std::fs::set_permissions(&part, std::fs::metadata(&file)?.permissions()))
        .and_then(|()| std::fs::rename(&part, &file));
    if written.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    Ok(written?)
}

/// What kind of conflict `path` is in; `None` when it is in none.
pub fn conflict_kind(repo_path: &Path, path: &str) -> Result<Option<ConflictKind>> {
    // "mode hash stage\tpath" for each version there is.
    let out = checked(repo_path, &["ls-files", "-u", "-z", "--full-name", "--", &from_top(path)])?;
    let versions: Vec<(&str, &str)> = (out.split('\0'))
        .filter_map(|record| record.split_once('\t'))
        .filter_map(|(info, _)| {
            let mut fields = info.split(' ');
            Some((fields.next()?, fields.nth(1)?))
        })
        .collect();
    if versions.is_empty() {
        return Ok(None);
    }
    let has = |stage: &str| versions.iter().any(|(_, at)| *at == stage);
    Ok(Some(if versions.iter().any(|(mode, _)| *mode == "160000") {
        ConflictKind::Submodule
    } else {
        match (has("1"), has("2"), has("3")) {
            (_, false, false) => ConflictKind::DeletedByBoth,
            (true, false, true) => ConflictKind::Deleted(Side::Ours),
            (true, true, false) => ConflictKind::Deleted(Side::Theirs),
            (false, true, false) => ConflictKind::OnlyIn(Side::Ours),
            (false, false, true) => ConflictKind::OnlyIn(Side::Theirs),
            (_, true, true) => {
                let link = versions.iter().any(|(mode, _)| *mode == "120000");
                // git's own test for "binary": a NUL byte near the start.
                let whole = link
                    || read_conflict_file(repo_path, path)
                        .is_ok_and(|bytes| bytes.iter().take(8000).any(|byte| *byte == 0));
                if whole { ConflictKind::Whole } else { ConflictKind::Lines }
            }
        }
    }))
}

/// `path` for git wherever ghh was started: counted from the top, and no
/// character in it a pattern.
fn from_top(path: &str) -> String {
    format!(":(top,literal){path}")
}

/// What the two sides are called. `labels`: what the marker lines of the
/// file say, for an operation that leaves nothing else to read (a stash).
pub fn conflict_sides(repo_path: &Path, labels: Option<&(String, String)>) -> Sides {
    let branch = || current_branch(repo_path).unwrap_or_else(|| "HEAD".into());
    let commit = |rev: &str| commit_summary(repo_path, rev);
    let label = |label: Option<&String>, else_: &str| {
        label.filter(|text| !text.is_empty() && *text != else_).cloned().unwrap_or_default()
    };
    let ours_label = label(labels.map(|names| &names.0), "ours");
    let theirs_label = label(labels.map(|names| &names.1), "theirs");
    match operation_in_progress(repo_path) {
        Some("rebase") => Sides {
            ours: format!("{} with your commits so far", rebase_base(repo_path)),
            theirs: match commit("REBASE_HEAD") {
                Some(summary) => format!("your commit {summary}"),
                None => theirs_label,
            },
        },
        Some("merge") => Sides {
            ours: branch(),
            theirs: match theirs_label.as_str() {
                "" => commit("MERGE_HEAD").unwrap_or_default(),
                // A pull merges `refs/remotes/origin/main`.
                full => short_ref_name(full).to_string(),
            },
        },
        Some("cherry-pick") => Sides { ours: branch(), theirs: commit("CHERRY_PICK_HEAD").unwrap_or(theirs_label) },
        Some("revert") => Sides {
            ours: branch(),
            theirs: commit("REVERT_HEAD").map_or(theirs_label, |summary| format!("without {summary}")),
        },
        _ => Sides { ours: if ours_label.is_empty() { branch() } else { ours_label }, theirs: theirs_label },
    }
}

/// The branch a rebase puts the commits on, or the start of its hash.
fn rebase_base(repo_path: &Path) -> String {
    let onto = git2::Repository::discover(repo_path).ok().and_then(|repo| {
        ["rebase-merge/onto", "rebase-apply/onto"]
            .iter()
            .find_map(|file| std::fs::read_to_string(repo.path().join(file)).ok())
    });
    let Some(onto) = onto.map(|hash| hash.trim().to_string()).filter(|hash| !hash.is_empty()) else {
        return "the new base".into();
    };
    let points_at = format!("--points-at={onto}");
    let named = checked(
        repo_path,
        &["for-each-ref", "--count=1", "--format=%(refname:lstrip=2)", &points_at, "refs/heads", "refs/remotes"],
    );
    match named.ok().and_then(|out| out.lines().next().map(String::from)) {
        Some(branch) => branch,
        None => onto.chars().take(7).collect(),
    }
}

/// Take the whole file from one side and mark it resolved. The side that
/// deleted the file deletes it.
pub fn take_whole_side(repo_path: &Path, path: &str, side: Side) -> Result<()> {
    let spec = from_top(path);
    if !has_version(repo_path, path, side) {
        return checked(repo_path, &["rm", "-q", "-f", "--", &spec]).map(|_| ());
    }
    checked(repo_path, &["checkout", &format!("--{}", side.word()), "--", &spec])?;
    mark_resolved(repo_path, path)
}

/// This side still has the file.
fn has_version(repo_path: &Path, path: &str, side: Side) -> bool {
    checked(repo_path, &["cat-file", "-e", &format!(":{}:{path}", side.stage())]).is_ok()
}

/// The file is right as it is: `git add`, also for one that is gone.
pub fn mark_resolved(repo_path: &Path, path: &str) -> Result<()> {
    checked(repo_path, &["add", "-A", "--", &from_top(path)]).map(|_| ())
}

/// The conflicts of the file as git made them, whatever was done to it
/// since, also after it was marked resolved.
pub fn conflict_again(repo_path: &Path, path: &str) -> Result<()> {
    checked(repo_path, &["checkout", "-m", "--", &from_top(path)]).map(|_| ())
}

/// A text that explains a conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Explain {
    /// What the side did to the common version.
    Changed(Side),
    /// The file on disk against the side.
    ResultAgainst(Side),
    /// The commits of the side that touched the file.
    Commits(Side),
}

/// The diff for [`Explain`]. Empty when there is none (the file is new on
/// both sides: there is no common version).
pub fn explain_conflict(repo_path: &Path, path: &str, what: Explain) -> Result<String> {
    let spec = from_top(path);
    let version = |stage: u8| format!(":{stage}:{path}");
    let diff = ["diff", "--no-color", "--no-ext-diff"];
    let log = ["log", "-p", "--no-color", "--no-ext-diff", "--first-parent", "-m"];
    let run = |start: &[&str], rest: &[&str]| checked(repo_path, &[start, rest].concat());
    match what {
        Explain::Changed(side) => {
            if checked(repo_path, &["cat-file", "-e", &version(1)]).is_err() || !has_version(repo_path, path, side) {
                return Ok(String::new());
            }
            run(&diff, &[&version(1), &version(side.stage())])
        }
        Explain::ResultAgainst(side) => {
            // The first line says only that the file is in conflict.
            let text = run(&diff, &[&format!("--{}", side.word()), "--", &spec])?;
            Ok(match text.split_once('\n') {
                Some((first, rest)) if first.starts_with("* Unmerged path") => rest.to_string(),
                _ => text,
            })
        }
        Explain::Commits(side) => {
            let other = ["CHERRY_PICK_HEAD", "REBASE_HEAD", "REVERT_HEAD"]
                .into_iter()
                .find(|name| checked(repo_path, &["rev-parse", "-q", "--verify", name]).is_ok());
            let merge = operation_in_progress(repo_path) == Some("merge");
            match (side, other) {
                (Side::Theirs, _) if merge => run(&log, &["MERGE_HEAD", "--not", "HEAD", "--", &spec]),
                (Side::Ours, _) if merge => run(&log, &["HEAD", "--not", "MERGE_HEAD", "--", &spec]),
                (Side::Theirs, Some(commit)) => run(&log, &["-1", commit, "--", &spec]),
                (Side::Theirs, None) => Ok(String::new()),
                // No point to stop at: the last one that touched the file.
                (Side::Ours, _) => run(&log, &["-1", "HEAD", "--", &spec]),
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::git::refs::testing::{repo, run};

    /// Two conflicts in `code.txt` of `main` against `feature`, not
    /// stopped on yet. `ours` and `theirs`: lines 2 and 8 of each.
    pub(crate) fn diverged(name: &str) -> PathBuf {
        let dir = repo(name);
        let text = |two: &str, eight: &str| format!("1\n{two}\n3\n4\n5\n6\n7\n{eight}\n9\n");
        let save = |two: &str, eight: &str, message: &str| {
            std::fs::write(dir.join("code.txt"), text(two, eight)).unwrap();
            run(&dir, &["add", "code.txt"]);
            run(&dir, &["commit", "-qm", message]);
        };
        save("2", "8", "base");
        run(&dir, &["checkout", "-q", "-b", "feature"]);
        save("2 theirs", "8 theirs", "feature change");
        run(&dir, &["checkout", "-q", "main"]);
        save("2 ours", "8 ours", "main change");
        dir
    }

    /// Run a git command that stops on a conflict.
    pub(crate) fn stops(dir: &Path, args: &[&str]) {
        assert!(checked(dir, args).is_err(), "git {args:?} went through");
    }

    fn cleanup(dir: &Path) {
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    fn joined(parts: &[Part]) -> Vec<u8> {
        parts.iter().flat_map(|part| match part {
            Part::Text(text) => text.clone(),
            Part::Conflict(conflict) => conflict.raw.clone(),
        }).collect()
    }

    /// The parts put together are the file again, byte for byte: Windows
    /// line ends, no line end at the end, bytes that are no UTF-8.
    #[test]
    fn parts_are_the_file_again() {
        let file = b"top\r\n<<<<<<< HEAD\r\nours \xff\r\n||||||| 1a2b3c4\r\nbase\r\n=======\r\n>>>>>>> 5d6e7f8 (a (b) c)\r\nend";
        let parts = parse(file).unwrap();
        assert_eq!(joined(&parts), file);
        let [Part::Text(top), Part::Conflict(conflict), Part::Text(end)] = &parts[..] else {
            panic!("{parts:?}");
        };
        assert_eq!((&top[..], &end[..]), (&b"top\r\n"[..], &b"end"[..]));
        assert_eq!((&conflict.ours[..], &conflict.theirs[..]), (&b"ours \xff\r\n"[..], &b""[..]), "the base is neither");
        assert_eq!(conflict.labels, ("HEAD".to_string(), "5d6e7f8 (a (b) c)".to_string()));
    }

    /// Lines that only look like markers are text, and a block that cannot
    /// be told apart for sure is refused with its line.
    #[test]
    fn unclear_markers_are_refused() {
        let heading = b"Title\n=======\n<<<<<<<<< nine\n<<<<<<<no blank\n";
        assert_eq!(parse(heading).unwrap(), [Part::Text(heading.to_vec())]);
        assert!(parse(b"").unwrap().is_empty());
        for (text, line) in [
            ("<<<<<<< a\nx\n=======\ny\n", 5),
            ("<<<<<<< a\nTitle\n=======\nx\n=======\ny\n>>>>>>> b\n", 5),
            ("<<<<<<< a\n<<<<<<< b\n", 2),
            ("x\n>>>>>>> b\n", 2),
            ("<<<<<<< a\nx\n>>>>>>> b\n", 3),
        ] {
            let error = parse(text.as_bytes()).unwrap_err();
            assert!(matches!(error, Error::ConflictMarkers(at) if at == line), "{text:?}: {error}");
        }
    }

    /// A merge, a cherry-pick, a revert, a rebase and a stash: the sides
    /// have names a person knows, in the rebase too, where they are the
    /// other way round.
    #[test]
    fn sides_are_named_after_the_operation() {
        let dir = diverged("conflict-names");
        let sides = || {
            let (_, parts) = load_conflicts(&dir, "code.txt").unwrap();
            let blocks: Vec<&Conflict> =
                parts.iter().filter_map(|part| if let Part::Conflict(block) = part { Some(block) } else { None }).collect();
            assert_eq!(blocks.len(), 2, "{parts:?}");
            conflict_sides(&dir, Some(&blocks[0].labels))
        };
        stops(&dir, &["merge", "feature"]);
        assert_eq!(sides(), Sides { ours: "main".into(), theirs: "feature".into() });
        run(&dir, &["merge", "--abort"]);

        // A pull merges the remote branch by its full name.
        run(&dir, &["update-ref", "refs/remotes/origin/main", "feature"]);
        stops(&dir, &["merge", "refs/remotes/origin/main"]);
        assert_eq!(sides(), Sides { ours: "main".into(), theirs: "origin/main".into() });
        run(&dir, &["merge", "--abort"]);
        run(&dir, &["update-ref", "-d", "refs/remotes/origin/main"]);

        stops(&dir, &["cherry-pick", "feature"]);
        let picked = sides();
        assert!(picked.ours == "main" && picked.theirs.contains("feature change"), "{picked:?}");
        run(&dir, &["cherry-pick", "--abort"]);

        run(&dir, &["checkout", "-q", "feature"]);
        stops(&dir, &["rebase", "main"]);
        let rebased = sides();
        assert_eq!(rebased.ours, "main with your commits so far");
        assert!(rebased.theirs.starts_with("your commit ") && rebased.theirs.contains("feature change"), "{rebased:?}");
        run(&dir, &["rebase", "--abort"]);

        std::fs::write(dir.join("code.txt"), "1\n2 stashed\n3\n4\n5\n6\n7\n8 stashed\n9\n").unwrap();
        run(&dir, &["stash"]);
        run(&dir, &["checkout", "-q", "main"]);
        stops(&dir, &["stash", "apply"]);
        assert_eq!(sides(), Sides { ours: "Updated upstream".into(), theirs: "Stashed changes".into() });
        cleanup(&dir);
    }

    /// Writing keeps the permissions, and never goes over a file somebody
    /// else changed; the conflict can be had again after all of it.
    #[cfg(unix)]
    #[test]
    fn a_file_is_written_only_over_what_was_read() {
        use std::os::unix::fs::PermissionsExt;
        let dir = diverged("conflict-write");
        stops(&dir, &["merge", "feature"]);
        let file = dir.join("code.txt");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (before, _) = load_conflicts(&dir, "code.txt").unwrap();
        write_conflict_file(&dir, "code.txt", &before, b"mine\n").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"mine\n");
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o755);
        let refused = write_conflict_file(&dir, "code.txt", &before, b"again\n").unwrap_err();
        assert!(matches!(refused, Error::ChangedOutside(_)), "{refused}");
        assert_eq!(std::fs::read(&file).unwrap(), b"mine\n");
        let left = std::fs::read_dir(&dir).unwrap().flatten().filter(|entry| entry.file_name().to_string_lossy().contains("ghh")).count();
        assert_eq!(left, 0, "no part file stays");

        mark_resolved(&dir, "code.txt").unwrap();
        assert_eq!(conflict_kind(&dir, "code.txt").unwrap(), None);
        conflict_again(&dir, "code.txt").unwrap();
        assert_eq!(conflict_kind(&dir, "code.txt").unwrap(), Some(ConflictKind::Lines));
        let (_, parts) = load_conflicts(&dir, "code.txt").unwrap();
        assert_eq!(parts.len(), 5);
        cleanup(&dir);
    }

    /// The last line of one side has no line end: taken, it has none.
    #[test]
    fn a_side_without_a_last_line_end_stays_so() {
        let dir = repo("conflict-no-end");
        let save = |text: &str, message: &str| {
            std::fs::write(dir.join("n.txt"), text).unwrap();
            run(&dir, &["add", "n.txt"]);
            run(&dir, &["commit", "-qm", message]);
        };
        save("1\n2\n", "base");
        run(&dir, &["checkout", "-q", "-b", "feature"]);
        save("1\ntheirs", "no end");
        run(&dir, &["checkout", "-q", "main"]);
        save("1\nours\n", "end");
        stops(&dir, &["merge", "feature"]);
        let (_, parts) = load_conflicts(&dir, "n.txt").unwrap();
        let Some(Part::Conflict(last)) = parts.last() else { panic!("{parts:?}") };
        assert_eq!((&last.ours[..], &last.theirs[..]), (&b"ours\n"[..], &b"theirs"[..]));
        cleanup(&dir);
    }

    /// The kinds without lines to choose in, and a whole side taken of each.
    #[test]
    fn whole_files_are_taken_from_a_side() {
        let dir = repo("conflict-kinds");
        let write = |file: &str, bytes: &[u8]| std::fs::write(dir.join(file), bytes).unwrap();
        for file in ["gone here.txt", "gone-there.txt", "pic.bin"] {
            write(file, b"base\0\n");
        }
        run(&dir, &["add", "."]);
        run(&dir, &["commit", "-qm", "base"]);
        run(&dir, &["checkout", "-q", "-b", "feature"]);
        write("gone here.txt", b"theirs\n");
        write("pic.bin", b"theirs\0\n");
        run(&dir, &["rm", "-q", "gone-there.txt"]);
        run(&dir, &["commit", "-qam", "feature"]);
        run(&dir, &["checkout", "-q", "main"]);
        write("gone-there.txt", b"ours\n");
        write("pic.bin", b"ours\0\n");
        run(&dir, &["rm", "-q", "gone here.txt"]);
        run(&dir, &["commit", "-qam", "main"]);
        stops(&dir, &["merge", "feature"]);
        let kind = |path: &str| conflict_kind(&dir, path).unwrap();
        assert_eq!(kind("gone here.txt"), Some(ConflictKind::Deleted(Side::Ours)));
        assert_eq!(kind("gone-there.txt"), Some(ConflictKind::Deleted(Side::Theirs)));
        assert_eq!(kind("pic.bin"), Some(ConflictKind::Whole));
        assert_eq!(kind("a.txt"), None);

        take_whole_side(&dir, "gone here.txt", Side::Ours).unwrap();
        take_whole_side(&dir, "gone-there.txt", Side::Ours).unwrap();
        take_whole_side(&dir, "pic.bin", Side::Theirs).unwrap();
        assert!(!dir.join("gone here.txt").exists());
        assert_eq!(std::fs::read(dir.join("gone-there.txt")).unwrap(), b"ours\n");
        assert_eq!(std::fs::read(dir.join("pic.bin")).unwrap(), b"theirs\0\n");
        assert!(crate::git::conflict_files(&dir).is_empty());
        cleanup(&dir);
    }

    /// Each explaining diff has the lines it is about, in a merge and in a
    /// cherry-pick.
    #[test]
    fn diffs_explain_the_sides() {
        let dir = diverged("conflict-explain");
        for args in [["merge", "feature"], ["cherry-pick", "feature"]] {
            stops(&dir, &args);
            let text = |what| explain_conflict(&dir, "code.txt", what).unwrap();
            let ours = text(Explain::Changed(Side::Ours));
            assert!(ours.contains("-2\n+2 ours") && !ours.contains("theirs"), "{ours}");
            assert!(text(Explain::Changed(Side::Theirs)).contains("+8 theirs"));
            let against = text(Explain::ResultAgainst(Side::Ours));
            assert!(against.starts_with("diff ") && against.contains("+2 theirs"), "{against}");
            let commits = text(Explain::Commits(Side::Theirs));
            assert!(commits.contains("feature change") && !commits.contains("main change"), "{commits}");
            assert!(text(Explain::Commits(Side::Ours)).contains("main change"));
            run(&dir, &[args[0], "--abort"]);
        }
        cleanup(&dir);
    }
}

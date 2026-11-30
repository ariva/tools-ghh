//! Reads the list row of a commit when the history is loaded.
//!
//! The object comes out of the packs through gitoxide (`gix`): on eight
//! threads it reads the 1.5 million commits of linux in 1.7 s where
//! libgit2 needs 5.4 s (ticket G-0031). What is made of the object — the
//! subject, the author's name, the time — is made here, the way libgit2
//! makes it, so the list is the same letter for letter whichever library
//! read it. (gitoxide's own `summary()` and name differ from libgit2's in
//! blanks and quotes: 589 subjects and 38 names of linux.)
//!
//! libgit2 stays the reader of last resort: for a repository gitoxide
//! cannot open, for a commit it cannot read or that is not written the
//! usual way, and when the hidden setting `history_reader` says so (for
//! diagnosis: it is in no list and no example, see docs/ARCHITECTURE.md).

use crate::git::error::Result;
use crate::git::models::CommitInfo;
use git2::{Oid, Repository};
use gix::objs::Find;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// The hidden setting `history_reader: "libgit2"`: gitoxide is not used
/// at all.
static LIBGIT2_ONLY: AtomicBool = AtomicBool::new(false);

/// Which library reads the commits of the history from now on (a load
/// that is running keeps the one it started with).
pub fn set_history_reader_libgit2(only: bool) {
    LIBGIT2_ONLY.store(only, Ordering::Relaxed);
}

/// What the reader threads of one load share: the repository as gitoxide
/// has it open (its object database is made to be shared), and how many
/// commits were handed to libgit2 after all.
pub(crate) struct HistoryReader {
    path: PathBuf,
    gix: Option<gix::ThreadSafeRepository>,
    by_libgit2: AtomicUsize,
}

impl HistoryReader {
    /// Opens the repository for a load. gitoxide not wanted, or it cannot
    /// open the repository: every commit is read by libgit2, as before.
    pub(crate) fn open(repo_path: &Path) -> Self {
        Self::open_with(repo_path, LIBGIT2_ONLY.load(Ordering::Relaxed))
    }

    /// As `open`, with the choice of the setting given.
    fn open_with(repo_path: &Path, libgit2_only: bool) -> Self {
        let gix = match libgit2_only {
            true => None,
            false => match gix::discover(repo_path) {
                Ok(repo) => Some(repo.into_sync()),
                Err(error) => {
                    tracing::warn!("history: gitoxide cannot open the repository ({error}); libgit2 reads it");
                    None
                }
            },
        };
        Self { path: repo_path.to_path_buf(), gix, by_libgit2: AtomicUsize::new(0) }
    }

    /// The reader of one thread.
    pub(crate) fn thread(&self) -> ThreadReader<'_> {
        ThreadReader {
            shared: self,
            objects: self.gix.as_ref().map(|repo| repo.to_thread_local().objects),
            buffer: Vec::new(),
            libgit2: None,
        }
    }

    /// The name of the library that read, for the log of a load; with the
    /// commits gitoxide left to libgit2, if there were any.
    pub(crate) fn report(&self) -> String {
        match (&self.gix, self.by_libgit2.load(Ordering::Relaxed)) {
            (None, _) => "libgit2".to_string(),
            (Some(_), 0) => "gitoxide".to_string(),
            (Some(_), left) => format!("gitoxide ({left} commits by libgit2)"),
        }
    }
}

/// Reads commits on one thread: its own handle to the object database,
/// its own buffer, and a libgit2 repository once one is needed.
pub(crate) struct ThreadReader<'a> {
    shared: &'a HistoryReader,
    objects: Option<gix::OdbHandle>,
    /// The bytes of the commit being read: one allocation for all of them.
    buffer: Vec<u8>,
    libgit2: Option<Repository>,
}

impl ThreadReader<'_> {
    /// The list row of the commit `oid` and the ids of its parents.
    pub(crate) fn read(&mut self, oid: Oid) -> Result<(CommitInfo, Vec<Oid>)> {
        if let Some(objects) = &self.objects
            && let Ok(id) = gix::ObjectId::try_from(oid.as_bytes())
            && let Ok(Some(object)) = objects.try_find(&id, &mut self.buffer)
            && object.kind == gix::objs::Kind::Commit
            && let Some(row) = parse_commit(oid, object.data)
        {
            return Ok(row);
        }
        // Not read, or not a commit as libgit2 would take it: libgit2
        // decides, and its answer (or its error) is the one of today.
        if self.objects.is_some() {
            self.shared.by_libgit2.fetch_add(1, Ordering::Relaxed);
        }
        if self.libgit2.is_none() {
            self.libgit2 = Some(Repository::discover(&self.shared.path)?);
        }
        let repo = self.libgit2.as_ref().expect("opened just above");
        super::history::read_commit_info(repo, oid)
    }
}

// ── a commit object, read the way libgit2 reads it ──────────────────────────

/// What C's `isspace` takes for a blank: libgit2 uses it for subjects.
fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// The row of a commit from the bytes of its object, field for field as
/// libgit2 gives them (`commit_parse`, `git_signature__parse`,
/// `git_commit_summary` of libgit2 1.8). `None` for an object that is
/// not laid out as git writes it: libgit2 is asked then.
fn parse_commit(oid: Oid, object: &[u8]) -> Option<(CommitInfo, Vec<Oid>)> {
    // The next line of the header, without its line break.
    fn line<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
        let end = rest.iter().position(|byte| *byte == b'\n')?;
        let line = &rest[..end];
        *rest = &rest[end + 1..];
        Some(line)
    }
    let mut rest = object;
    // The tree is always the first field.
    line(&mut rest)?.strip_prefix(b"tree ")?;
    let mut parents = Vec::new();
    let mut header = line(&mut rest)?;
    while let Some(hex) = header.strip_prefix(b"parent ") {
        parents.push(Oid::from_str(std::str::from_utf8(hex).ok()?).ok()?);
        header = line(&mut rest)?;
    }
    let author = signature(header.strip_prefix(b"author ")?)?;
    // "Some tools create multiple author fields, ignore the extra ones."
    header = line(&mut rest)?;
    while header.starts_with(b"author ") {
        signature(&header[7..])?;
        header = line(&mut rest)?;
    }
    // libgit2 refuses a commit without a committer it can read.
    signature(header.strip_prefix(b"committer ")?)?;
    // More header lines (gpgsig, encoding, mergetag) up to the empty
    // line; the message is what follows it.
    let message = loop {
        if rest.first() == Some(&b'\n') {
            break &rest[1..];
        }
        if rest.is_empty() {
            break rest;
        }
        match rest.iter().position(|byte| *byte == b'\n') {
            Some(end) => rest = &rest[end + 1..],
            None => rest = &[],
        }
    };
    let (name, seconds, offset_minutes) = author;
    Some((
        CommitInfo {
            hash: oid.to_string(),
            message: text(&summary(message)),
            full_message: None,
            author_name: text(&name),
            author_email: String::new(),
            timestamp: seconds,
            offset_minutes,
            parent_indices: None,
            is_merge: parents.len() > 1,
            graph_prefix: String::new(),
            graph_prefix_lanes: Vec::new(),
        },
        parents,
    ))
}

/// Bytes as the text ghh shows: libgit2 hands out C strings, which end at
/// a zero byte, and git2 gives no text at all when the bytes are not
/// UTF-8 — ghh then shows nothing.
fn text(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len());
    std::str::from_utf8(&bytes[..end]).unwrap_or("").to_string()
}

/// Name, seconds and offset in minutes of `Name <e-mail> 1700000000 +0200`
/// (`git_signature__parse`). `None`: libgit2 would refuse it.
fn signature(line: &[u8]) -> Option<(Vec<u8>, i64, i32)> {
    let mail_start = line.iter().rposition(|byte| *byte == b'<')?;
    let mail_end = line.iter().rposition(|byte| *byte == b'>')?;
    if mail_end <= mail_start {
        return None;
    }
    // The name without what git calls crud at both ends: blanks, control
    // characters, and . , : ; < > " \ '
    let crud = |byte: &u8| *byte <= 32 || b",:;<>\"\\'".contains(byte);
    let mut name = &line[..mail_start];
    while name.first().is_some_and(crud) {
        name = &name[1..];
    }
    while name.last().is_some_and(crud) {
        name = &name[..name.len() - 1];
    }
    let (mut seconds, mut offset) = (0i64, 0i32);
    // "Do we even have a time at the end of the signature?"
    if mail_end + 2 < line.len() {
        let (number, used) = integer(&line[mail_end + 2..])?;
        seconds = number;
        let zone = mail_end + 2 + used + 1;
        if zone < line.len() {
            // A zone that cannot be read counts as none.
            let sign = line[zone];
            let hhmm = match sign {
                b'+' | b'-' => integer(&line[zone + 1..]).map_or(0, |(hhmm, _)| hhmm),
                _ => 0,
            };
            let (hours, minutes) = (hhmm / 100, hhmm % 100);
            // "only store timezone if it's not overflowing"
            if i32::try_from(hhmm).is_ok() && hours <= 14 && minutes <= 59 {
                offset = (hours * 60 + minutes) as i32;
                if sign == b'-' {
                    offset = -offset;
                }
            }
        }
    }
    Some((name.to_vec(), seconds, offset))
}

/// A decimal number at the start of `bytes`, as C's `strtol` reads one:
/// blanks, an optional sign, digits. The value and how many bytes it took;
/// `None` without a digit or when it does not fit.
fn integer(bytes: &[u8]) -> Option<(i64, usize)> {
    let mut at = bytes.iter().take_while(|byte| is_space(**byte)).count();
    let negative = match bytes.get(at) {
        Some(b'-') => {
            at += 1;
            true
        }
        Some(b'+') => {
            at += 1;
            false
        }
        _ => false,
    };
    let digits = bytes[at..].iter().take_while(|byte| byte.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let mut value: i64 = 0;
    for digit in &bytes[at..at + digits] {
        let digit = i64::from(digit - b'0');
        value = match negative {
            true => value.checked_mul(10)?.checked_sub(digit)?,
            false => value.checked_mul(10)?.checked_add(digit)?,
        };
    }
    Some((value, at + digits))
}

/// The subject of a message: its first paragraph on one line
/// (`git_commit_summary`). Line breaks at the start are skipped; a run of
/// blanks that holds a line break becomes one blank, any other run is kept
/// as it is; blanks at the end are dropped; a line of blanks only ends the
/// paragraph as an empty line does.
fn summary(message: &[u8]) -> Vec<u8> {
    // A C string: it ends at the first zero byte.
    let end = message.iter().position(|byte| *byte == 0).unwrap_or(message.len());
    let message = &message[..end];
    let start = message.iter().take_while(|byte| **byte == b'\n').count();
    let message = &message[start..];
    let mut summary = Vec::new();
    // Where the run of blanks not written yet began, and whether it holds
    // a line break.
    let mut blanks: Option<(usize, bool)> = None;
    for (at, &byte) in message.iter().enumerate() {
        if byte == b'\n' {
            // The end of the first paragraph: the end of the text, an
            // empty line, or a line of blanks only.
            let after = &message[at + 1..];
            let blank_line = after.iter().find(|next| !matches!(**next, b' ' | b'\t' | 0x0b | 0x0c | b'\r'));
            if matches!(blank_line, None | Some(b'\n')) {
                break;
            }
        }
        if is_space(byte) {
            let (_, has_break) = blanks.get_or_insert((at, false));
            *has_break |= byte == b'\n';
        } else {
            if let Some((from, has_break)) = blanks.take() {
                match has_break {
                    true => summary.push(b' '),
                    false => summary.extend_from_slice(&message[from..at]),
                }
            }
            summary.push(byte);
        }
    }
    summary
}

#[cfg(test)]
mod tests {
    use super::{HistoryReader, parse_commit, signature, summary};
    use git2::{Oid, Repository};

    fn subject(message: &str) -> String {
        String::from_utf8(summary(message.as_bytes())).unwrap()
    }

    /// The subject as libgit2 makes it, on the cases where gitoxide and
    /// `git log` give something else (found on the history of linux).
    #[test]
    fn subject_is_the_first_paragraph_as_libgit2_gives_it() {
        assert_eq!(subject("one line\n"), "one line");
        assert_eq!(subject("one line"), "one line");
        assert_eq!(subject("subject\n\nbody\n"), "subject");
        // Two lines of one paragraph: joined by one blank, also when the
        // first ends in a blank (`git log` shows two there).
        assert_eq!(subject("smb3: do not start\nlaundromat\n\nbody"), "smb3: do not start laundromat");
        assert_eq!(subject("dir leases \ndisabled\n"), "dir leases disabled");
        // A blank at the start stays (gitoxide cuts it); blanks inside a
        // line stay as they are.
        assert_eq!(subject(" drm/amd: fix\n"), " drm/amd: fix");
        assert_eq!(subject("two  blanks\tand a tab\n"), "two  blanks\tand a tab");
        // Empty lines at the start are skipped; blanks at the end go.
        assert_eq!(subject("\n\nsubject  \n\nbody"), "subject");
        // A line of blanks ends the paragraph like an empty one.
        assert_eq!(subject("subject\n   \nbody"), "subject");
        assert_eq!(subject(""), "");
        assert_eq!(subject("\n\n"), "");
        // A zero byte ends the text, as it ends a C string.
        assert_eq!(summary(b"sub\0ject\n"), b"sub");
    }

    /// Name, time and zone of an author line as libgit2 reads them.
    #[test]
    fn author_line_is_read_as_libgit2_reads_it() {
        let read = |line: &str| signature(line.as_bytes()).map(|(name, time, zone)| (String::from_utf8(name).unwrap(), time, zone));
        assert_eq!(read("Ned Flanders <ned@x> 1700000000 +0200"), Some(("Ned Flanders".into(), 1_700_000_000, 120)));
        assert_eq!(read("Ned <ned@x> 1700000000 -0530"), Some(("Ned".into(), 1_700_000_000, -330)));
        // Quotes and dots around a name are "crud" and go; inside it they stay.
        assert_eq!(read("\"Kipp N. Davis\" <k@x> 1 +0000"), Some(("Kipp N. Davis".into(), 1, 0)));
        assert_eq!(read(" O'Neil, jr. <o@x> 1 +0000").unwrap().0, "O'Neil, jr.");
        // A no-break space at the end of a name is no crud: it stays.
        assert_eq!(read("Linfeng Sun\u{a0} <l@x> 1 +0000").unwrap().0, "Linfeng Sun\u{a0}");
        // No name at all; a zone out of range or unreadable counts as none.
        assert_eq!(read("<nobody@x> 5 +0000"), Some((String::new(), 5, 0)));
        assert_eq!(read("A <a@x> 5 +9900"), Some(("A".into(), 5, 0)));
        assert_eq!(read("A <a@x> 5 zone"), Some(("A".into(), 5, 0)));
        // No time: zero, as libgit2 leaves it.
        assert_eq!(read("A <a@x>"), Some(("A".into(), 0, 0)));
        // What libgit2 refuses: no e-mail in brackets, a time that is none.
        assert_eq!(read("A a@x 5 +0000"), None);
        assert_eq!(read("A <a@x> soon +0000"), None);
    }

    /// A commit object by hand: parents, a second author line, a signature
    /// over several lines, no message.
    #[test]
    fn commit_objects_are_parsed_like_libgit2_parses_them() {
        let oid = Oid::from_str("1111111111111111111111111111111111111111").unwrap();
        let (row, parents) = parse_commit(
            oid,
            b"tree 2222222222222222222222222222222222222222\n\
              parent 3333333333333333333333333333333333333333\n\
              parent 4444444444444444444444444444444444444444\n\
              author A U Thor <a@x> 1700000000 +0100\n\
              author Second <s@x> 5 +0000\n\
              committer C <c@x> 1700000001 +0000\n\
              gpgsig -----BEGIN-----\n \n line\n -----END-----\n\
              encoding ISO-8859-1\n\
              \n\
              Merge it\n\nbody\n",
        )
        .unwrap();
        assert_eq!((row.message.as_str(), row.author_name.as_str()), ("Merge it", "A U Thor"));
        assert_eq!((row.timestamp, row.offset_minutes, row.is_merge), (1_700_000_000, 60, true));
        assert_eq!(parents.len(), 2);
        assert_eq!(row.hash, "1111111111111111111111111111111111111111");
        // No empty line, no message: an empty subject.
        let (row, parents) =
            parse_commit(oid, b"tree 2222222222222222222222222222222222222222\nauthor A <a@x> 1 +0000\ncommitter C <c@x> 1 +0000\n").unwrap();
        assert_eq!((row.message.as_str(), parents.len(), row.is_merge), ("", 0, false));
        // Not what git writes: left to libgit2.
        assert!(parse_commit(oid, b"blob\n").is_none());
        assert!(parse_commit(oid, b"tree 2222222222222222222222222222222222222222\ncommitter C <c@x> 1 +0000\n\nx").is_none());
        assert!(parse_commit(oid, b"tree 22\nauthor A <a@x> 1 +0000\n\nno committer").is_none());
    }

    /// Every commit of a repository read by gitoxide and by libgit2: the
    /// same row, field for field. The repository has what differs between
    /// the libraries elsewhere: a merge, blanks around a subject, a subject
    /// over two lines, an empty message, a quoted name.
    #[test]
    fn both_readers_give_the_same_rows() {
        use crate::git::refs::testing::{repo, run};
        let dir = repo("reader-same");
        let odd = [
            (" a blank first", "\"Quoted Name\""),
            ("two lines \nof one subject\n\nand a body", "Dots. And, Commas;"),
            ("\n\nempty lines first  ", "Trailing Blank\u{a0}"),
            ("tab\tinside  two blanks", "O'Neil"),
        ];
        for (n, (message, name)) in odd.iter().enumerate() {
            std::fs::write(dir.join("odd.txt"), format!("{n}\n")).unwrap();
            run(&dir, &["add", "."]);
            let author = format!("{name} <odd@example.com>");
            run(&dir, &["commit", "-q", "--cleanup=verbatim", "--author", &author, "-m", message]);
        }
        run(&dir, &["commit", "-q", "--allow-empty", "--allow-empty-message", "-m", ""]);
        run(&dir, &["checkout", "-q", "-b", "side", "HEAD~2"]);
        run(&dir, &["commit", "-q", "--allow-empty", "-m", "side one"]);
        run(&dir, &["checkout", "-q", "-"]);
        run(&dir, &["merge", "-q", "--no-ff", "-m", "Merge done", "side"]);

        let ids: Vec<Oid> = {
            let repo = Repository::open(&dir).unwrap();
            let mut walk = repo.revwalk().unwrap();
            walk.push_glob("refs/*").unwrap();
            walk.map(|id| id.unwrap()).collect()
        };
        assert!(ids.len() >= 8, "{}", ids.len());
        let libgit2 = Repository::open(&dir).unwrap();
        let shared = HistoryReader::open(&dir);
        let mut reader = shared.thread();
        for id in &ids {
            let (by_gitoxide, parents_gitoxide) = reader.read(*id).unwrap();
            let (by_libgit2, parents_libgit2) = crate::git::history::read_commit_info(&libgit2, *id).unwrap();
            assert_eq!(by_gitoxide, by_libgit2, "{id}");
            assert_eq!(parents_gitoxide, parents_libgit2, "{id}");
        }
        assert_eq!(shared.report(), "gitoxide", "none was left to libgit2");
        // The odd ones are really in it, as libgit2 shows them.
        let subjects: Vec<String> = ids.iter().map(|id| reader.read(*id).unwrap().0.message).collect();
        for subject in [" a blank first", "two lines of one subject", "empty lines first", "tab\tinside  two blanks", "", "Merge done"] {
            assert!(subjects.iter().any(|said| said == subject), "{subject:?} in {subjects:?}");
        }
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The same comparison over every commit of a real repository, named
    /// by `GHH_COMPARE_REPO`; not part of `just check` (linux takes a
    /// minute):
    ///
    ///   GHH_COMPARE_REPO=~/dev/ariva/to-test/linux.git \
    ///       cargo test --release both_readers_agree_on_a_whole_repository -- --ignored --nocapture
    #[test]
    #[ignore = "needs GHH_COMPARE_REPO; reads every commit of that repository twice"]
    fn both_readers_agree_on_a_whole_repository() {
        let Some(dir) = std::env::var_os("GHH_COMPARE_REPO").map(std::path::PathBuf::from) else {
            eprintln!("GHH_COMPARE_REPO is not set: nothing compared");
            return;
        };
        let listed = std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["rev-list", "--all"])
            .output()
            .unwrap();
        let ids: Vec<Oid> = String::from_utf8(listed.stdout)
            .unwrap()
            .lines()
            .map(|line| Oid::from_str(line).unwrap())
            .collect();
        let libgit2 = Repository::discover(&dir).unwrap();
        let shared = HistoryReader::open(&dir);
        let mut reader = shared.thread();
        let mut differing = 0;
        for id in &ids {
            let ours = reader.read(*id).unwrap();
            let theirs = crate::git::history::read_commit_info(&libgit2, *id).unwrap();
            if ours != theirs {
                differing += 1;
                if differing <= 10 {
                    eprintln!("{id}:\n  gitoxide {:?}\n  libgit2  {:?}", ours.0, theirs.0);
                }
            }
        }
        eprintln!("{} commits compared in {}; read by {}; {differing} differ", ids.len(), dir.display(), shared.report());
        assert_eq!(differing, 0);
    }

    /// With the setting on libgit2, and for a commit that is not there,
    /// libgit2 answers — with its row or with its error.
    #[test]
    fn libgit2_reads_when_gitoxide_is_not_wanted_or_cannot() {
        use crate::git::refs::testing::repo;
        let dir = repo("reader-fallback");
        let head = Repository::open(&dir).unwrap().head().unwrap().target().unwrap();
        let shared = HistoryReader::open(&dir);
        let missing = Oid::from_str("dead00000000000000000000000000000000beef").unwrap();
        assert!(shared.thread().read(missing).is_err(), "libgit2's error");
        assert_eq!(shared.report(), "gitoxide (1 commits by libgit2)");

        let only = HistoryReader::open_with(&dir, true);
        assert_eq!(only.report(), "libgit2");
        assert!(only.thread().read(head).is_ok());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

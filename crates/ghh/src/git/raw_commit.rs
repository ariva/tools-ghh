//! A commit as the bytes git stores. The rewrites of `history.rs` change
//! fields of it and leave the rest alone: text in another encoding, names
//! libgit2 would trim, and header lines ghh knows nothing about.

use crate::git::error::{Error, Result};
use git2::{ObjectType, Oid, Repository, Time};
use std::collections::HashMap;
use std::path::Path;
use std::process::Command;

pub(super) struct RawCommit {
    /// `<name> <value>` in the order of the object, with the lines that
    /// go on with a blank, without the line end.
    headers: Vec<Vec<u8>>,
    message: Vec<u8>,
}

/// Who wrote or committed, and when.
#[derive(Clone, Copy)]
pub(super) enum Role {
    Author,
    Committer,
}

impl Role {
    fn header(self) -> &'static str {
        match self {
            Self::Author => "author",
            Self::Committer => "committer",
        }
    }
}

impl RawCommit {
    pub fn read(repo: &Repository, oid: Oid) -> Result<Self> {
        let odb = repo.odb()?;
        let object = odb.read(oid)?;
        let mut rest = object.data();
        let mut headers: Vec<Vec<u8>> = Vec::new();
        while let Some(&first) = rest.first() {
            let end = rest.iter().position(|byte| *byte == b'\n').unwrap_or(rest.len());
            let line = &rest[..end];
            rest = rest.get(end + 1..).unwrap_or(&[]);
            match headers.last_mut() {
                _ if line.is_empty() => break,
                Some(header) if first == b' ' => {
                    header.push(b'\n');
                    header.extend_from_slice(line);
                }
                _ => headers.push(line.to_vec()),
            }
        }
        Ok(Self { headers, message: rest.to_vec() })
    }

    /// Store it. No ref is moved.
    pub fn write(&self, repo: &Repository) -> Result<Oid> {
        let mut object = Vec::new();
        for header in &self.headers {
            object.extend_from_slice(header);
            object.push(b'\n');
        }
        object.push(b'\n');
        object.extend_from_slice(&self.message);
        Ok(repo.odb()?.write(ObjectType::Commit, &object)?)
    }

    fn value(&self, name: &str) -> Option<&[u8]> {
        self.headers.iter().find_map(|header| header.strip_prefix(name.as_bytes())?.strip_prefix(b" "))
    }

    fn set(&mut self, name: &str, value: &[u8]) {
        let is = |header: &Vec<u8>| header.strip_prefix(name.as_bytes()).is_some_and(|rest| rest.starts_with(b" "));
        if let Some(header) = self.headers.iter_mut().find(|header| is(header)) {
            *header = [name.as_bytes(), b" ", value].concat();
        }
    }

    fn remove(&mut self, name: &str) {
        self.headers.retain(|header| !header.strip_prefix(name.as_bytes()).is_some_and(|rest| rest.starts_with(b" ")));
    }

    /// Every parent that was rewritten is replaced by its copy
    /// (`copies`: old id, new id). `false`: none was.
    pub fn move_onto(&mut self, copies: &HashMap<Oid, Oid>) -> bool {
        let copy_of = |hex: &[u8]| copies.get(&Oid::from_str(std::str::from_utf8(hex).ok()?).ok()?);
        let mut moved = false;
        for header in &mut self.headers {
            if let Some(copy) = header.strip_prefix(b"parent ").and_then(copy_of) {
                *header = format!("parent {copy}").into_bytes();
                moved = true;
            }
        }
        // The signed tag a merge brought in names the commit it is on.
        self.headers.retain(|header| {
            let tagged = header.strip_prefix(b"mergetag object ").and_then(|rest| rest.split(|byte| *byte == b'\n').next());
            tagged.and_then(copy_of).is_none()
        });
        moved
    }

    /// A signature is one of the old bytes: not valid for any others.
    pub fn unsign(&mut self) {
        self.remove("gpgsig");
        self.remove("gpgsig-sha256");
    }

    /// All text of it as UTF-8, when it says that it is in another
    /// encoding: the text of an edit is UTF-8, and a commit has one
    /// encoding. `oid` is the commit this one was read from; git converts.
    pub fn convert_to_utf8(&mut self, repo_path: &Path, oid: Oid) -> Result<()> {
        let Some(encoding) = self.value("encoding") else {
            return Ok(());
        };
        let refused = || Error::CommitEncoding {
            hash: oid.to_string()[..7].to_string(),
            encoding: String::from_utf8_lossy(encoding).into_owned(),
        };
        let text = String::from_utf8(text_by_git(repo_path, &oid.to_string())?).map_err(|_| refused())?;
        let [author, author_email, committer, committer_email, message] =
            text.splitn(5, '\0').collect::<Vec<_>>()[..]
        else {
            return Err(refused());
        };
        self.set_who(Role::Author, Some(author), Some(author_email));
        self.set_who(Role::Committer, Some(committer), Some(committer_email));
        self.set_message(message);
        self.remove("encoding");
        Ok(())
    }

    pub fn set_tree(&mut self, tree: Oid) {
        self.set("tree", tree.to_string().as_bytes());
    }

    pub fn set_message(&mut self, message: &str) {
        self.message = message.as_bytes().to_vec();
    }

    /// Change the name or the e-mail; the one that is `None` and the date
    /// keep their bytes.
    pub fn set_who(&mut self, role: Role, name: Option<&str>, email: Option<&str>) {
        let Some((who, when)) = self.value(role.header()).and_then(split_date) else {
            return;
        };
        let start = who.iter().rposition(|byte| *byte == b'<').unwrap_or(who.len());
        let old_name = who[..start].trim_ascii_end();
        let old_email = who.get(start + 1..).unwrap_or(&[]);
        let value = [
            name.map_or(old_name, str::as_bytes),
            b" <",
            email.map_or(old_email, str::as_bytes),
            b">",
            when,
        ]
        .concat();
        self.set(role.header(), &value);
    }

    pub fn set_date(&mut self, role: Role, time: &Time) {
        let Some((who, _)) = self.value(role.header()).and_then(split_date) else {
            return;
        };
        let offset = time.offset_minutes();
        let sign = if offset < 0 { '-' } else { '+' };
        let (hours, minutes) = (offset.abs() / 60, offset.abs() % 60);
        let when = format!("> {} {sign}{hours:02}{minutes:02}", time.seconds());
        let value = [who, when.as_bytes()].concat();
        self.set(role.header(), &value);
    }

    /// The commit that takes the place of `oldest` and the ones above it:
    /// people and dates of this one, content and parents given, and no
    /// header line of another tool.
    pub fn combined(mut self, tree: Oid, oldest: &RawCommit, message: &str) -> Self {
        let parents = oldest.headers.iter().filter(|header| header.starts_with(b"parent ")).cloned();
        let who = self.headers.drain(..).filter(|header| header.starts_with(b"author ") || header.starts_with(b"committer "));
        let headers = std::iter::once(format!("tree {tree}").into_bytes()).chain(parents).chain(who).collect();
        Self { headers, message: message.as_bytes().to_vec() }
    }
}

/// `Name <mail` and ` 1700000000 +0200` of the value of an `author` line.
fn split_date(value: &[u8]) -> Option<(&[u8], &[u8])> {
    let end = value.iter().rposition(|byte| *byte == b'>')?;
    Some((&value[..end], &value[end + 1..]))
}

/// Author, e-mail, committer, e-mail and message of a commit, a zero byte
/// between them, converted to UTF-8 by git from the encoding the commit
/// names. Bytes git cannot convert come as they are.
fn text_by_git(repo_path: &Path, hash: &str) -> Result<Vec<u8>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["-c", "log.showSignature=false", "log", "-1", "--no-patch", "--encoding=UTF-8"])
        .args(["--format=tformat:%an%x00%ae%x00%cn%x00%ce%x00%B", hash, "--"])
        .output()?;
    if !output.status.success() {
        return Err(Error::cli(&output.stderr));
    }
    // The line end of the format is not part of the message.
    let mut text = output.stdout;
    if text.last() == Some(&b'\n') {
        text.pop();
    }
    Ok(text)
}

/// The whole message of a commit, to be read. One that is not UTF-8 is
/// converted by git; what no one can read becomes replacement characters.
pub(super) fn message_text(repo_path: &Path, commit: &git2::Commit) -> String {
    if let Ok(text) = std::str::from_utf8(commit.message_bytes()) {
        return text.to_string();
    }
    let converted = text_by_git(repo_path, &commit.id().to_string()).ok();
    let message = converted.as_deref().and_then(|text| text.splitn(5, |byte| *byte == 0).nth(4));
    String::from_utf8_lossy(message.unwrap_or(commit.message_bytes())).into_owned()
}

/// The name of the author, read as [`message_text`] reads the message.
pub(super) fn author_text(repo_path: &Path, commit: &git2::Commit) -> String {
    let author = commit.author();
    if let Ok(text) = std::str::from_utf8(author.name_bytes()) {
        return text.to_string();
    }
    let converted = text_by_git(repo_path, &commit.id().to_string()).ok();
    let name = converted.as_deref().and_then(|text| text.split(|byte| *byte == 0).next());
    String::from_utf8_lossy(name.unwrap_or(author.name_bytes())).into_owned()
}

#[cfg(test)]
mod tests {
    use crate::git::refs::testing::{repo, run};
    use crate::git::{get_commit_details, get_commit_full_message, load_commits, modify_commit, squash_commits};
    use std::path::{Path, PathBuf};
    use std::process::Command;

    fn out(dir: &Path, args: &[&str]) -> Vec<u8> {
        let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        out.stdout
    }

    fn hash(dir: &Path, rev: &str) -> String {
        String::from_utf8(out(dir, &["rev-parse", rev])).unwrap().trim().to_string()
    }

    /// The commit object without its `parent` lines.
    fn object(dir: &Path, rev: &str) -> Vec<u8> {
        let raw = out(dir, &["cat-file", "commit", rev]);
        raw.split_inclusive(|byte| *byte == b'\n').filter(|line| !line.starts_with(b"parent ")).collect::<Vec<_>>().concat()
    }

    /// `žą` in ISO-8859-13, as message and as author.
    const LEGACY: &[u8] = b"\xfe\xe0 subject\n\nbody \xfe\n";

    /// Commits `one`, `two`, then one declared as ISO-8859-13, one that is
    /// no UTF-8 and does not say so, and one with a signature and a
    /// header line of another tool.
    fn legacy_repo(name: &str) -> PathBuf {
        let dir = repo(name);
        let commit = |text: &str| {
            std::fs::write(dir.join(format!("{text}.txt")), text).unwrap();
            run(&dir, &["add", "-A"]);
            run(&dir, &["commit", "-qm", text]);
        };
        commit("one");
        commit("two");
        let add = |headers: &[u8]| {
            let tree = hash(&dir, "HEAD^{tree}");
            let start = format!("tree {tree}\nparent {}\n", hash(&dir, "HEAD"));
            let raw = [start.as_bytes(), headers, b"\n", LEGACY].concat();
            let file = dir.join(".git/raw");
            std::fs::write(&file, raw).unwrap();
            let id = String::from_utf8(out(&dir, &["hash-object", "-t", "commit", "-w", file.to_str().unwrap()])).unwrap();
            run(&dir, &["reset", "-q", "--soft", id.trim()]);
        };
        let who: &[u8] = b"author \xfe. <a@b> 1700000000 +0200\ncommitter C\xe0 <c@d> 1700000001 -0130\n";
        add(&[who, b"encoding ISO-8859-13\n"].concat());
        add(who);
        add(b"author A <a@b> 1700000000 +0000\ncommitter C <c@d> 1700000000 +0000\ngpgsig -----BEGIN-----\n x\n -----END-----\nchange-id abc\n");
        dir
    }

    #[test]
    fn commits_above_a_rewritten_one_keep_every_byte() {
        let dir = legacy_repo("raw-above");
        let before = [object(&dir, "HEAD~2"), object(&dir, "HEAD~1")];
        let signed = || String::from_utf8_lossy(&object(&dir, "HEAD")).into_owned();
        let check = |what: &str| {
            assert!([object(&dir, "HEAD~2"), object(&dir, "HEAD~1")] == before, "{what}");
            assert!(signed().contains("\nchange-id abc\n\n") && !signed().contains("gpgsig") && !signed().contains("END"), "{what}: {}", signed());
            run(&dir, &["fsck", "--strict"]);
        };
        modify_commit(&dir, &hash(&dir, "HEAD~3"), Some("two, edited"), None, None, None).unwrap();
        check("edit");
        squash_commits(&dir, &hash(&dir, "HEAD~4"), &[hash(&dir, "HEAD~3")], "both").unwrap();
        check("squash");
        assert_eq!(out(&dir, &["log", "-1", "--format=%s", "HEAD~3"]), b"both\n");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// What is not edited stays; with a declared encoding the commit is
    /// UTF-8 as a whole once its text is edited.
    #[test]
    fn an_edit_of_such_a_commit_changes_only_what_was_edited() {
        let dir = legacy_repo("raw-edit");
        let shown = |rev: &str| {
            let text = out(&dir, &["log", "-1", "--encoding=UTF-8", "--format=%an|%cn|%ad|%cd|%B", "--date=raw", rev]);
            String::from_utf8_lossy(&text).trim_end().to_string()
        };
        let has = |rev: &str, text: &[u8]| object(&dir, rev).windows(text.len()).any(|part| part == text);
        // The date alone: the bytes of the text stay.
        modify_commit(&dir, &hash(&dir, "HEAD~2"), None, None, None, Some("1600000000")).unwrap();
        assert_eq!(shown("HEAD~2"), "ž.|Cą|1600000000 +0200|1600000000 +0200|žą subject\n\nbody ž");
        assert!(has("HEAD~2", LEGACY) && has("HEAD~2", b"\nencoding ISO-8859-13\n"));
        // The name: message and committer are converted with it.
        modify_commit(&dir, &hash(&dir, "HEAD~2"), None, Some("Žygis"), None, None).unwrap();
        assert_eq!(shown("HEAD~2"), "Žygis|Cą|1600000000 +0200|1600000000 +0200|žą subject\n\nbody ž");
        assert!(has("HEAD~2", "\n\nžą subject\n\nbody ž\n".as_bytes()) && !has("HEAD~2", b"encoding"));
        // Nothing declared: nothing is converted, nothing lost.
        modify_commit(&dir, &hash(&dir, "HEAD~1"), Some("new ž"), None, None, None).unwrap();
        assert!(has("HEAD~1", b"author \xfe. <a@b> 1700000000 +0200\ncommitter C\xe0 <c@d> 1700000001 -0130\n\nnew \xc5\xbe"));
        // An encoding git does not know: refused, but for the date.
        let raw = String::from_utf8_lossy(&out(&dir, &["cat-file", "commit", "HEAD~3"])).replace("\n\n", "\nencoding no-such\n\n").into_bytes();
        std::fs::write(dir.join(".git/raw"), [raw, b"\xfe\n".to_vec()].concat()).unwrap();
        let unknown = String::from_utf8(out(&dir, &["hash-object", "-t", "commit", "-w", dir.join(".git/raw").to_str().unwrap()])).unwrap();
        let tip = hash(&dir, "HEAD");
        run(&dir, &["reset", "-q", "--soft", unknown.trim()]);
        let refused = modify_commit(&dir, "HEAD", None, Some("B"), None, None).unwrap_err().to_string();
        assert!(refused.contains("'no-such'") && hash(&dir, "HEAD") == unknown.trim(), "{refused}");
        modify_commit(&dir, "HEAD", None, None, None, Some("1600000000")).unwrap();
        run(&dir, &["reset", "-q", "--soft", &tip]);
        // An edit without a change: the same commit.
        let head = hash(&dir, "HEAD");
        modify_commit(&dir, &hash(&dir, "HEAD~1"), None, None, None, None).unwrap();
        assert_eq!(hash(&dir, "HEAD"), head);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn such_text_is_shown_and_never_empty() {
        let dir = legacy_repo("raw-shown");
        let commits = load_commits(&dir, Default::default()).unwrap();
        assert_eq!((commits[1].message.as_str(), commits[2].message.as_str()), ("\u{fffd}\u{fffd} subject", "\u{fffd}\u{fffd} subject"));
        assert!(commits[2].author_name.starts_with('\u{fffd}'));
        let declared = hash(&dir, "HEAD~2");
        assert_eq!(get_commit_full_message(&dir, &declared).unwrap().trim_end(), "žą subject\n\nbody ž");
        assert_eq!(get_commit_details(&dir, &declared, None).unwrap().full_message.trim_end(), "žą subject\n\nbody ž");
        assert!(get_commit_full_message(&dir, &hash(&dir, "HEAD~1")).unwrap().contains(" subject"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The rewrites git does itself: move, cherry-pick, amend.
    #[test]
    fn git_keeps_such_messages_in_its_own_rewrites() {
        let dir = legacy_repo("raw-git");
        // git rebases no commit without changes: each gets one.
        let base = hash(&dir, "HEAD~3");
        let text = |rev: &str| String::from_utf8_lossy(&out(&dir, &["log", "-1", "--encoding=UTF-8", "--format=%B", rev])).trim_end().to_string();
        std::fs::write(dir.join("new.txt"), "new").unwrap();
        run(&dir, &["reset", "-q", "--soft", "HEAD~2"]);
        run(&dir, &["add", "-A"]);
        crate::git::amend_staged(&dir).unwrap();
        assert_eq!(text("HEAD"), "žą subject\n\nbody ž", "amend");
        let declared = hash(&dir, "HEAD");
        run(&dir, &["reset", "-q", "--hard", "HEAD~2"]);
        crate::git::cherry_pick(&dir, Default::default(), &declared, Default::default()).unwrap();
        assert_eq!(text("HEAD"), "žą subject\n\nbody ž", "cherry-pick");
        crate::git::cherry_pick(&dir, Default::default(), &base, Default::default()).unwrap();
        let todo = [hash(&dir, "HEAD"), hash(&dir, "HEAD~1")];
        crate::git::move_commit(&dir, &todo[1], &todo).unwrap();
        assert_eq!((text("HEAD").as_str(), text("HEAD~1").as_str()), ("žą subject\n\nbody ž", "two"), "move");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

//! File names in the text of a patch. git and libgit2 put a name in
//! quotes, its bytes as octal numbers, when it has a `"`, a `\` or a
//! control character; with other than ASCII characters libgit2 does it
//! always, git unless `core.quotePath` is off.

use std::borrow::Cow;

/// A name as git prints it, read: the quotes off when it has some.
pub fn plain_name(name: &str) -> Cow<'_, str> {
    match name.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')) {
        Some(quoted) => String::from_utf8_lossy(&unescaped(quoted)).into_owned().into(),
        None => name.into(),
    }
}

/// The new path from a `diff --git a/<old> b/<new>` line; `None` for any
/// other line.
pub fn diff_header_path(line: &str) -> Option<String> {
    let names = line.strip_prefix("diff --git ")?;
    // `a/x b/x`, one name twice: right also for a name with " b/" in it.
    if let Some((old, new)) = names.split_at_checked(names.len() / 2)
        && let (Some(old), Some(new)) = (old.strip_prefix("a/"), new.strip_prefix(" b/"))
        && old == new
    {
        return Some(new.to_string());
    }
    if !names.starts_with("a/") && !names.starts_with("\"a/") {
        return None;
    }
    // Inside of quotes there is no quote without a `\` before it.
    if let Some(at) = names.find(" \"b/").filter(|_| names.ends_with('"')) {
        return plain_name(&names[at + 1..]).strip_prefix("b/").map(String::from);
    }
    names.split_once(" b/").map(|(_, path)| path.to_string())
}

/// The header of a file in a patch, or its "Binary files … differ" line,
/// with the names readable: `"a/\305\276.txt"` is `a/ž.txt`. A name that
/// has a `"`, a `\`, a control character or bytes that are not UTF-8 keeps
/// its quotes: they say where it ends, and what it is.
pub(super) fn readable_names(header: &str) -> Cow<'_, str> {
    if !header.contains("\\") {
        return header.into();
    }
    let mut out = String::with_capacity(header.len());
    let mut rest = header;
    while let Some(start) = rest.find('"') {
        let Some(length) = quoted_length(&rest[start + 1..]) else {
            break;
        };
        let end = start + length + 2;
        out.push_str(&rest[..start]);
        match String::from_utf8(unescaped(&rest[start + 1..end - 1])) {
            Ok(name) if !name.contains(['"', '\\']) && !name.contains(char::is_control) => out.push_str(&name),
            _ => out.push_str(&rest[start..end]),
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out.into()
}

/// The length of a quoted text up to the quote that ends it.
fn quoted_length(text: &str) -> Option<usize> {
    let mut escaped = false;
    text.bytes().position(|byte| {
        let ends = byte == b'"' && !escaped;
        escaped = byte == b'\\' && !escaped;
        ends
    })
}

/// The bytes of a name from between its quotes.
fn unescaped(quoted: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(quoted.len());
    let mut bytes = quoted.bytes().peekable();
    while let Some(byte) = bytes.next() {
        if byte != b'\\' {
            out.push(byte);
            continue;
        }
        match bytes.next() {
            Some(digit @ b'0'..=b'7') => {
                let mut number = u32::from(digit - b'0');
                for _ in 0..2 {
                    if let Some(digit) = bytes.next_if(|byte| matches!(byte, b'0'..=b'7')) {
                        number = number * 8 + u32::from(digit - b'0');
                    }
                }
                out.push(number as u8);
            }
            Some(b'a') => out.push(7),
            Some(b'b') => out.push(8),
            Some(b't') => out.push(b'\t'),
            Some(b'n') => out.push(b'\n'),
            Some(b'v') => out.push(11),
            Some(b'f') => out.push(12),
            Some(b'r') => out.push(b'\r'),
            Some(other) => out.push(other),
            None => out.push(b'\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::git::refs::testing::{repo, run};
    #[cfg(unix)]
    use crate::git::{ChangesOf, changes_text, get_commit_details, get_commit_diff, get_file_diff, load_status, working_tree_patch};

    #[test]
    fn names_are_read_with_and_without_quotes() {
        let path = |line: &str| diff_header_path(line);
        let is = |path: &str| Some(path.to_string());
        assert_eq!(path("diff --git a/x b/x"), is("x"));
        assert_eq!(path("diff --git a/a b/c b/a b/c"), is("a b/c"));
        assert_eq!(path("diff --git a/old.rs b/new.rs"), is("new.rs"));
        assert_eq!(path(r#"diff --git "a/\305\276.txt" "b/\305\276.txt""#), is("ž.txt"));
        assert_eq!(path(r#"diff --git "a/q\" \"b/\\.txt" "b/q\" \"b/\\.txt""#), is(r#"q" "b/\.txt"#));
        assert_eq!(path(r#"diff --git a/old.rs "b/\tnew""#), is("\tnew"));
        assert_eq!(path(r#"diff --git "a/\told" b/new"#), is("new"));
        assert_eq!((path("+diff --git a/x b/x"), path("diff --git ž"), path("diff --git ")), (None, None, None));

        let readable = readable_names("diff --git \"a/\\305\\276 x\" \"b/\\305\\276 x\"\n--- /dev/null\n+++ \"b/\\305\\276 x\"\n");
        assert_eq!(readable, "diff --git a/ž x b/ž x\n--- /dev/null\n+++ b/ž x\n");
        for kept in [r#"+++ "b/a\"b""#, r#"+++ "b/a\\b""#, r#"+++ "b/a\nb""#, r#"+++ "b/\377""#, r#"+++ "b/\305"#] {
            assert_eq!(readable_names(kept), kept);
        }
    }

    /// Every patch the panes show names such files, text and binary, and
    /// the Files column finds them all.
    #[cfg(unix)]
    #[test]
    fn every_patch_has_the_files_with_unusual_names() {
        use crate::app::models::parse_diff_files;
        let dir = repo("names");
        let names = ["a.txt", "q\"uote.txt", "ąžuolas 日本.txt", "žalia.bin"];
        let write = |text: &str| {
            for name in names {
                let nul = if name.ends_with(".bin") { "\0" } else { "" };
                std::fs::write(dir.join(name), format!("{text}{nul}\n")).unwrap();
            }
        };
        let check = |what: &str, text: &str| {
            let lines: Vec<String> = text.lines().map(String::from).collect();
            let mut files: Vec<_> = parse_diff_files(&lines).into_iter().map(|file| (file.path, file.additions)).collect();
            files.sort();
            let wanted: Vec<_> = names.iter().map(|name| (name.to_string(), usize::from(!name.ends_with(".bin")))).collect();
            assert_eq!(files, wanted, "{what}: {text}");
            assert!(text.contains("diff --git a/ąžuolas 日本.txt b/ąžuolas 日本.txt\n"), "{what}: {text}");
            assert!(text.contains("\n+++ b/ąžuolas 日本.txt") && text.contains("Binary file žalia.bin\n"), "{what}: {text}");
        };
        let tree = || working_tree_patch(&dir, &load_status(&dir).unwrap(), None).unwrap().lines.join("\n");
        write("one");
        run(&dir, &["add", "-A"]);
        run(&dir, &["commit", "-qm", "names"]);
        check("commit", &get_commit_diff(&dir, "HEAD").unwrap());
        write("two");
        check("unstaged", &tree());
        for file in load_status(&dir).unwrap() {
            let text = get_file_diff(&dir, &file).unwrap();
            let lines: Vec<String> = text.lines().map(String::from).collect();
            assert_eq!(parse_diff_files(&lines)[0].path, file.path, "{text}");
        }
        run(&dir, &["add", "-A"]);
        check("staged", &tree());
        run(&dir, &["stash", "-q"]);
        check("stash", &changes_text(&dir, &ChangesOf::Stash(crate::git::ref_hash(&dir, "refs/stash").unwrap())).unwrap());
        assert!(crate::git::stash_stat(&dir, "stash@{0}").unwrap().contains("ąžuolas 日本.txt"));
        run(&dir, &["stash", "pop", "-q", "--index"]);
        run(&dir, &["commit", "-qm", "two"]);
        check("show", &changes_text(&dir, &ChangesOf::Commit("HEAD".into())).unwrap());
        check("between", &changes_text(&dir, &ChangesOf::Between("HEAD^".into(), "HEAD".into())).unwrap());
        let read_ahead = get_commit_details(&dir, "HEAD", Some(1000)).unwrap().diff.unwrap();
        assert!(read_ahead.contains("Binary files a/žalia.bin and b/žalia.bin differ"), "{read_ahead}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

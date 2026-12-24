//! Staging and unstaging one hunk of a file, or some of its changed
//! lines, or throwing it away: the part is cut out of git's own diff and handed to `git apply`.
//!
//! The text of a diff pane is never applied. It leaves out `\r` and lines
//! that are not UTF-8, and holds lines of ghh's own. It only says which
//! hunk is meant: the patch is made of git's bytes, and only when git
//! still has that very hunk.

use crate::git::error::{Error, Result};
use crate::git::models::{FileStatus, StageState};
use std::path::Path;
use std::process::Command;

/// One hunk of a raw patch.
struct Hunk<'a> {
    /// The two sides of its header, `12,7` each; a count of 1 is left out.
    old: &'a str,
    new: &'a str,
    /// The lines under the header, with their line ends.
    body: Vec<&'a [u8]>,
}

/// `12,7` -> `12`, `12` -> `12`.
fn start_of(side: &str) -> &str {
    side.split_once(',').map_or(side, |(start, _)| start)
}

/// The two sides of a hunk header, `@@ -12,7 +12,9 @@ fn main() {`.
fn sides(header: &str) -> Option<(&str, &str)> {
    let mut words = header.strip_prefix("@@ -")?.split(' ');
    Some((words.next()?, words.next()?.strip_prefix('+')?))
}

impl Hunk<'_> {
    /// `shown`, the lines of a hunk in a diff pane, is this hunk: the
    /// same place and the same lines, as far as a pane shows them
    /// (`patch_text` in `staging.rs`).
    fn is_shown_as(&self, shown: &[String]) -> bool {
        let Some((header, lines)) = shown.split_first() else {
            return false;
        };
        let body = (self.body.iter()).filter_map(|line| {
            let line = std::str::from_utf8(line).ok()?;
            Some(line.trim_end_matches('\n').trim_end_matches('\r'))
        });
        // libgit2 puts an empty line before "\ No newline at end of file".
        // A line of the file is never empty here, it has its sign.
        sides(header) == Some((self.old, self.new)) && body.eq(lines.iter().map(String::as_str).filter(|line| !line.is_empty()))
    }

    /// The hunk as the only one of a patch, with all of its changed lines
    /// or only the `picked` ones (one `bool` per line of the body).
    ///
    /// A changed line that is not picked stays as it is in the file that
    /// is patched: a line that file has becomes context, one it does not
    /// have is left out. `None`: a last line without a line end would get
    /// other lines after it, which no patch can say.
    ///
    /// Its header says where it starts in the old and in the new file, and
    /// the two differ by what the hunks before it add. `git apply` looks
    /// first where the side it produces starts. Those other hunks are not
    /// applied, so that is the wrong place, and lines that repeat in the
    /// file could match there. Both sides get the start in the file that
    /// is patched: the old one, or with `reverse` the new one.
    fn alone(&self, picked: Option<&[bool]>, reverse: bool) -> Option<Vec<u8>> {
        // The sign of the changed lines the patched file has.
        let (had, side) = if reverse { (b'+', self.new) } else { (b'-', self.old) };
        let mut body = Vec::new();
        // Lines of the old and the new side, and whether the last one of
        // the side had no line end.
        let (mut count, mut ended) = ([0usize; 2], [false; 2]);
        // The sides the line before is on; none when it was left out.
        let mut on = [false; 2];
        for (index, line) in self.body.iter().enumerate() {
            let sign = line[0];
            if sign == b'\\' {
                // "\ No newline at end of file" is about the line before.
                if on != [false; 2] {
                    (0..2).filter(|side| on[*side]).for_each(|side| ended[side] = true);
                    body.extend_from_slice(line);
                }
                continue;
            }
            let sign = match picked.is_none_or(|picked| picked[index]) || sign == b' ' {
                true => sign,
                false if sign == had => b' ',
                false => {
                    on = [false; 2];
                    continue;
                }
            };
            on = [sign != b'+', sign != b'-'];
            for side in (0..2).filter(|side| on[*side]) {
                if ended[side] {
                    return None;
                }
                count[side] += 1;
            }
            body.push(sign);
            body.extend_from_slice(&line[1..]);
        }
        // A side without lines is an empty or a missing file: line 0.
        let start: usize = start_of(side).parse().ok()?;
        let [old, new] = count.map(|count| format!("{},{count}", if count == 0 { 0 } else { start.max(1) }));
        let mut out = format!("@@ -{old} +{new} @@\n").into_bytes();
        out.extend(body);
        Some(out)
    }

    /// Which lines of the body are the lines `range` of the hunk as it is
    /// shown (`is_shown_as`). `None`: the hunk has lines a pane does not
    /// show, and a choice between lines has to be one between all.
    fn picked(&self, shown: &[String], range: &std::ops::Range<usize>) -> Option<Vec<bool>> {
        if self.body.iter().any(|line| std::str::from_utf8(line).is_err()) {
            return None;
        }
        let lines = shown.iter().enumerate().skip(1).filter(|(_, line)| !line.is_empty());
        Some(lines.map(|(index, _)| range.contains(&index)).collect())
    }
}

/// The header of a patch that deletes or adds a file, for one that only
/// changes it: some lines of the file stay.
fn as_changed(header: Vec<&[u8]>) -> Vec<Vec<u8>> {
    // `--- a/x`, or `--- "a/\303\244"` for a name git quotes.
    let name = |sign: &[u8]| {
        let line = header.iter().find(|line| line.starts_with(sign))?;
        let at = line.iter().position(|byte| *byte == b'/')?;
        // Not `/dev/null`, which has nothing before the slash.
        matches!(line.get(at.checked_sub(1)?), Some(b'a' | b'b')).then_some((line, at - 1))
    };
    let Some((line, at)) = name(b"--- ").or_else(|| name(b"+++ ")) else {
        return header.into_iter().map(<[u8]>::to_vec).collect();
    };
    let side = |sign: &[u8], letter: u8| [sign, &line[4..at], &[letter], &line[at + 1..]].concat();
    vec![header[0].to_vec(), side(b"--- ", b'a'), side(b"+++ ", b'b')]
}

/// The header of the file and the hunks of `patch`, the diff of one file.
fn split_patch(patch: &[u8]) -> (Vec<&[u8]>, Vec<Hunk<'_>>) {
    let mut lines = patch.split_inclusive(|byte| *byte == b'\n').peekable();
    let mut header = Vec::new();
    while let Some(line) = lines.next_if(|line| !line.starts_with(b"@@ ")) {
        header.push(line);
    }
    let mut hunks = Vec::new();
    while let Some(line) = lines.next() {
        // The text after the second `@@` may be no UTF-8; the numbers are.
        let numbers = line.utf8_chunks().next().map_or("", |chunk| chunk.valid());
        let Some((old, new)) = sides(numbers) else {
            break;
        };
        let mut body = Vec::new();
        while let Some(line) = lines.next_if(|line| matches!(line.first(), Some(b' ' | b'+' | b'-' | b'\\'))) {
            body.push(line);
        }
        hunks.push(Hunk { old, new, body });
    }
    (header, hunks)
}

/// The diff of `file` on its side (staged or not) as git prints it, with
/// the settings of the user that would change its form switched off: it
/// has to have the hunks the diff pane has (`get_file_diff`).
fn raw_diff(root: &Path, file: &FileStatus) -> Result<Vec<u8>> {
    let mut command = Command::new("git");
    command.arg("--literal-pathspecs").arg("-C").arg(root);
    command.args(["--no-optional-locks", "-c", "diff.suppressBlankEmpty=false", "diff"]);
    if file.stage_state == StageState::Staged {
        command.arg("--cached");
    }
    command.args([
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "--no-indent-heuristic",
        "--diff-algorithm=myers",
        "--unified=3",
        "--inter-hunk-context=0",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "--",
    ]);
    output_of(command.arg(&file.path))
}

/// Stage one hunk of `file` (with `picked`: only its changed lines among
/// the lines `picked` of `shown`), or take it out of what is staged when the
/// entry is a staged one. The working tree is not touched.
///
/// `shown`: the lines of the hunk as the diff pane has them, its header
/// first. When git has no such hunk any more (the file or the index was
/// changed since) nothing is done: [`Error::HunkGone`].
pub(super) fn toggle_hunk(repo_path: &Path, file: &FileStatus, shown: &[String], picked: Option<std::ops::Range<usize>>) -> Result<()> {
    if file.stage_state == StageState::Untracked {
        return stage_lines_of_new(repo_path, file, shown, picked);
    }
    let reverse = file.stage_state == StageState::Staged;
    apply_part(repo_path, file, shown, picked, reverse, &["--cached"])
}

/// Stage the picked lines of an untracked file: git has no diff of it, so
/// the index gets a file of just these lines. What is not staged is a
/// change of that file afterwards.
fn stage_lines_of_new(
    repo_path: &Path,
    file: &FileStatus,
    shown: &[String],
    picked: Option<std::ops::Range<usize>>,
) -> Result<()> {
    use super::staging::with_input;
    let root = crate::git::worktree_root(repo_path).ok_or(Error::NoWorkdir)?;
    let meta = root.join(&file.path).symlink_metadata()?;
    // The pane shows the text of the file a link points at.
    if !meta.is_file() {
        return Err(Error::HunkGone(file.path.clone()));
    }
    // As `git add` would store it: line ends and filters applied.
    let mut command = Command::new("git");
    command.arg("-C").arg(&root).args(["hash-object", "-w", "--"]).arg(&file.path);
    let stored = output_of(&mut command)?;
    let stored = String::from_utf8_lossy(&stored).trim().to_string();
    let text = output_of(Command::new("git").arg("-C").arg(&root).args(["cat-file", "blob", &stored]))?;
    let lines: Vec<&[u8]> = text.split_inclusive(|byte| *byte == b'\n').collect();
    let as_shown = |line: &&[u8]| {
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        line.strip_suffix(b"\r").unwrap_or(line).to_vec()
    };
    let body = shown.get(1..).unwrap_or(&[]);
    if !lines.iter().map(as_shown).eq(body.iter().map(|line| line.as_bytes().get(1..).unwrap_or(&[]).to_vec())) {
        return Err(Error::HunkGone(file.path.clone()));
    }
    let part: Vec<u8> = (lines.iter().enumerate())
        .filter(|(index, _)| picked.as_ref().is_none_or(|picked| picked.contains(&(index + 1))))
        .flat_map(|(_, line)| line.iter().copied())
        .collect();
    let part = with_input(repo_path, &["hash-object", "-w", "--stdin"], &part)?;
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o100 != 0
            && crate::git::config_value(repo_path, "core.fileMode").as_deref() != Some("false")
    };
    #[cfg(not(unix))]
    let executable = false;
    let mode = if executable { "100755" } else { "100644" };
    let entry = format!("{mode},{},{}", part.trim(), file.path);
    with_input(repo_path, &["update-index", "--add", "--cacheinfo", &entry], &[]).map(drop)
}

/// What `command` prints, or its error as the error.
fn output_of(command: &mut Command) -> Result<Vec<u8>> {
    let output = command.output()?;
    match output.status.success() {
        true => Ok(output.stdout),
        false => Err(Error::Cli(String::from_utf8_lossy(&output.stderr).trim().to_string())),
    }
}

/// Throw the same part of an unstaged entry away: the file on disk has
/// there what the index has. The index is not touched. The caller keeps
/// what is lost (`snapshot_changes`).
pub fn discard_hunk(repo_path: &Path, file: &FileStatus, shown: &[String], picked: Option<std::ops::Range<usize>>) -> Result<()> {
    apply_part(repo_path, file, shown, picked, true, &[])
}

/// Cut the part out of the diff of `file` and apply it, `reverse`: take it
/// back out of the new side. `to`: the option of `git apply` that names
/// what is patched; none is the working tree.
fn apply_part(
    repo_path: &Path,
    file: &FileStatus,
    shown: &[String],
    picked: Option<std::ops::Range<usize>>,
    reverse: bool,
    to: &[&str],
) -> Result<()> {
    let root = crate::git::worktree_root(repo_path).ok_or(Error::NoWorkdir)?;
    let patch = raw_diff(&root, file)?;
    let (header, hunks) = split_patch(&patch);
    // The "hunk" of a submodule is the hash it points at.
    if header.iter().any(|line| line.trim_ascii_end().ends_with(b" 160000")) {
        return Err(Error::SubmoduleHunk(file.path.clone()));
    }
    let hunk = (hunks.iter()).find(|hunk| hunk.is_shown_as(shown)).ok_or_else(|| Error::HunkGone(file.path.clone()))?;
    let chosen = match &picked {
        Some(range) => Some(hunk.picked(shown, range).ok_or_else(|| Error::HiddenLines(file.path.clone()))?),
        None => None,
    };
    // Every changed line picked: the hunk as it is.
    let chosen = chosen.filter(|chosen| (hunk.body.iter().zip(chosen)).any(|(line, picked)| !picked && matches!(line[0], b'+' | b'-')));
    let part = hunk.alone(chosen.as_deref(), reverse).ok_or_else(|| Error::LinesAtTheEnd(file.path.clone()))?;
    // What is left of a deleted file, or of a new one taken back, is a file.
    let goes: &[u8] = if reverse { b"new file mode " } else { b"deleted file mode " };
    let mut alone = match chosen.is_some() && header.iter().any(|line| line.starts_with(goes)) {
        true => as_changed(header).concat(),
        // A changed file mode is no part of a hunk: it stays where it is.
        false => (header.into_iter())
            .filter(|line| !line.starts_with(b"old mode ") && !line.starts_with(b"new mode "))
            .collect::<Vec<_>>()
            .concat(),
    };
    alone.extend(part);
    // Spaces are applied as they are, whatever the user set for `git apply`.
    let mut args = vec!["-c", "apply.ignoreWhitespace=no", "apply", "--whitespace=nowarn"];
    args.extend(to);
    if reverse {
        args.push("--reverse");
    }
    args.push("-");
    super::staging::with_input(repo_path, &args, &alone).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::toggle_hunk as toggle;
    use crate::git::refs::testing::{repo, run};
    use crate::git::{get_file_diff, load_status};
    use std::path::PathBuf;

    fn whole(dir: &Path, file: &FileStatus, shown: &[String]) -> Result<()> {
        toggle(dir, file, shown, None)
    }

    /// The entry of `path` on one side of the status.
    fn entry(dir: &Path, path: &str, state: StageState) -> FileStatus {
        let files = load_status(dir).unwrap();
        let found = files.iter().find(|file| file.path == path && file.stage_state == state);
        found.unwrap_or_else(|| panic!("{path} {state:?} not in {files:?}")).clone()
    }

    /// The hunks of an entry as the diff pane shows them.
    fn shown(dir: &Path, file: &FileStatus) -> Vec<Vec<String>> {
        let mut hunks: Vec<Vec<String>> = Vec::new();
        for line in get_file_diff(dir, file).unwrap().lines() {
            if line.starts_with("@@ -") {
                hunks.push(Vec::new());
            }
            if let Some(hunk) = hunks.last_mut() {
                hunk.push(line.into());
            }
        }
        hunks
    }

    /// What the index holds of `path`, byte for byte.
    fn staged_bytes(dir: &Path, path: &str) -> Vec<u8> {
        let out = Command::new("git").arg("-C").arg(dir).args(["show", &format!(":{path}")]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        out.stdout
    }

    /// A file name git has to quote. Windows takes neither `"` nor `*` in
    /// a name: there the space and the letter outside ASCII are left.
    fn odd_name(name: &str) -> String {
        match cfg!(windows) {
            true => name.replace(['"', '*'], "'"),
            false => name.to_string(),
        }
    }

    /// A repository with `before` committed as `path` and `after` in the
    /// working tree.
    fn changed(name: &str, path: &str, before: &[u8], after: &[u8]) -> PathBuf {
        let dir = repo(name);
        std::fs::write(dir.join(path), before).unwrap();
        run(&dir, &["add", "--", path]);
        run(&dir, &["commit", "-qm", "before"]);
        std::fs::write(dir.join(path), after).unwrap();
        dir
    }

    fn gone(dir: PathBuf) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// `line 1` … `line 40`, with what `change` makes of some of them
    /// (an empty text: the line is left out).
    fn lines(change: &[(usize, &str)]) -> String {
        (1..=40)
            .map(|n| match change.iter().find(|(line, _)| *line == n) {
                Some((_, text)) => text.to_string(),
                None => format!("line {n}\n"),
            })
            .collect()
    }

    /// Each of three hunks alone: the index gets that one and no other,
    /// and gives it back.
    #[test]
    fn one_hunk_is_staged_and_unstaged_alone() {
        let all = [(2, "line 2\nnew a\nnew b\n"), (20, ""), (39, "changed 39\n")];
        let dir = changed("hunk-alone", "a.rs", lines(&[]).as_bytes(), lines(&all).as_bytes());
        for at in 0..3 {
            let unstaged = entry(&dir, "a.rs", StageState::Unstaged);
            let hunks = shown(&dir, &unstaged);
            assert_eq!(hunks.len(), 3);
            whole(&dir, &unstaged, &hunks[at]).unwrap();
            assert_eq!(staged_bytes(&dir, "a.rs"), lines(&all[at..=at]).as_bytes(), "hunk {at}");
            let staged = entry(&dir, "a.rs", StageState::Staged);
            whole(&dir, &staged, &shown(&dir, &staged)[0]).unwrap();
            assert_eq!(staged_bytes(&dir, "a.rs"), lines(&[]).as_bytes());
        }
        // Taken back out of three that are staged.
        run(&dir, &["add", "a.rs"]);
        let staged = entry(&dir, "a.rs", StageState::Staged);
        whole(&dir, &staged, &shown(&dir, &staged)[1]).unwrap();
        assert_eq!(staged_bytes(&dir, "a.rs"), lines(&[all[0], all[2]]).as_bytes());
        // The file itself was never written.
        assert_eq!(std::fs::read(dir.join("a.rs")).unwrap(), lines(&all).as_bytes());
        gone(dir);
    }

    /// Blocks that repeat: the hunk lands in its own block, not in one
    /// that looks the same where the hunks before it would have moved it.
    #[test]
    fn a_hunk_goes_to_its_own_place_among_repeated_lines() {
        let block = "{\n  a\n  b\n  c\n  d\n  e\n  f\n}\n";
        let before = block.repeat(12);
        // 16 lines are put in on top: the hunk starts that much further
        // down in the new file, exactly where another block is in the old.
        let mut blocks = vec![block.to_string(); 12];
        blocks[6] = block.replace("  d\n", "  D\n");
        let top: String = (1..=16).map(|n| format!("top {n}\n")).collect();
        let after = top + &blocks.concat();
        let dir = changed("hunk-place", "a.rs", before.as_bytes(), after.as_bytes());
        let unstaged = entry(&dir, "a.rs", StageState::Unstaged);
        let hunks = shown(&dir, &unstaged);
        whole(&dir, &unstaged, hunks.last().unwrap()).unwrap();
        assert_eq!(String::from_utf8(staged_bytes(&dir, "a.rs")).unwrap(), blocks.concat());
        // And back, out of everything staged.
        run(&dir, &["add", "a.rs"]);
        let staged = entry(&dir, "a.rs", StageState::Staged);
        whole(&dir, &staged, shown(&dir, &staged).last().unwrap()).unwrap();
        assert_eq!(String::from_utf8(staged_bytes(&dir, "a.rs")).unwrap(), after.replace("  D\n", "  d\n"));
        gone(dir);
    }

    /// Line ends, bytes that are not UTF-8 and a last line without an
    /// end reach the index as they are in the file.
    #[test]
    fn bytes_are_staged_as_they_are() {
        let cases: [(&str, &[u8], &[u8]); 6] = [
            ("crlf", b"a\r\nb\r\nc\r\n", b"a\r\nB\r\nc\r\n"),
            ("latin1", b"a\nb\nc\n", b"a\nb\xe4\xf6\nc\n"),
            ("end-gone", b"a\nb\n", b"a\nb"),
            ("end-back", b"a\nb", b"a\nb\nc\n"),
            ("emptied", b"a\nb\n", b""),
            ("filled", b"", b"a\n\n\nb\n"),
        ];
        for (name, before, after) in cases {
            let dir = changed(&format!("hunk-{name}"), "a.txt", before, after);
            let unstaged = entry(&dir, "a.txt", StageState::Unstaged);
            whole(&dir, &unstaged, &shown(&dir, &unstaged)[0]).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(staged_bytes(&dir, "a.txt"), after, "{name}");
            let staged = entry(&dir, "a.txt", StageState::Staged);
            whole(&dir, &staged, &shown(&dir, &staged)[0]).unwrap_or_else(|e| panic!("{name} back: {e}"));
            assert_eq!(staged_bytes(&dir, "a.txt"), before, "{name} back");
            gone(dir);
        }
    }

    /// Names git quotes, and settings of the user that change how git
    /// prints or applies a patch.
    #[test]
    fn odd_names_and_settings_of_the_user_do_not_matter() {
        let after = lines(&[(3, "line 3  \n"), (30, "\n")]);
        let path = &odd_name("a \"b\" * \u{e4}.txt");
        let dir = changed("hunk-names", path, lines(&[]).as_bytes(), after.as_bytes());
        for (key, value) in [
            ("diff.noprefix", "true"),
            ("diff.mnemonicPrefix", "true"),
            ("diff.context", "0"),
            ("diff.interHunkContext", "40"),
            ("diff.algorithm", "histogram"),
            ("diff.suppressBlankEmpty", "true"),
            ("color.ui", "always"),
            ("apply.whitespace", "fix"),
            ("apply.ignoreWhitespace", "change"),
        ] {
            run(&dir, &["config", key, value]);
        }
        let unstaged = entry(&dir, path, StageState::Unstaged);
        // From a folder below the root as well.
        std::fs::create_dir(dir.join("sub")).unwrap();
        for hunk in shown(&dir, &unstaged) {
            whole(&dir.join("sub"), &unstaged, &hunk).unwrap();
        }
        assert_eq!(staged_bytes(&dir, path), after.as_bytes());
        gone(dir);
    }

    /// A deleted file and a file staged as new are one hunk.
    #[test]
    fn a_deleted_and_a_new_file_are_one_hunk() {
        let dir = changed("hunk-whole", "a.txt", b"a\nb\n", b"");
        std::fs::remove_file(dir.join("a.txt")).unwrap();
        let deleted = entry(&dir, "a.txt", StageState::Unstaged);
        whole(&dir, &deleted, &shown(&dir, &deleted)[0]).unwrap();
        let staged = entry(&dir, "a.txt", StageState::Staged);
        assert_eq!(staged.status_char, 'D');
        whole(&dir, &staged, &shown(&dir, &staged)[0]).unwrap();
        assert_eq!(entry(&dir, "a.txt", StageState::Unstaged).status_char, 'D');

        std::fs::write(dir.join("n.txt"), "new\n").unwrap();
        run(&dir, &["add", "n.txt"]);
        let new = entry(&dir, "n.txt", StageState::Staged);
        whole(&dir, &new, &shown(&dir, &new)[0]).unwrap();
        entry(&dir, "n.txt", StageState::Untracked);
        gone(dir);
    }

    /// The mode of a file is no part of its hunks.
    #[cfg(unix)]
    #[test]
    fn a_changed_mode_stays_unstaged() {
        use std::os::unix::fs::PermissionsExt;
        let dir = changed("hunk-mode", "a.sh", b"a\n", b"b\n");
        std::fs::set_permissions(dir.join("a.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let unstaged = entry(&dir, "a.sh", StageState::Unstaged);
        whole(&dir, &unstaged, &shown(&dir, &unstaged)[0]).unwrap();
        assert_eq!(staged_bytes(&dir, "a.sh"), b"b\n");
        let listed = Command::new("git").arg("-C").arg(&dir).args(["ls-files", "-s", "a.sh"]).output().unwrap().stdout;
        assert!(listed.starts_with(b"100644"));
        assert!(get_file_diff(&dir, &unstaged).unwrap().contains("new mode 100755"));
        gone(dir);
    }

    /// The file was changed after its diff was read: nothing is staged.
    #[test]
    fn a_hunk_git_no_longer_has_is_refused() {
        let dir = changed("hunk-old", "a.txt", lines(&[]).as_bytes(), lines(&[(5, "five\n")]).as_bytes());
        let unstaged = entry(&dir, "a.txt", StageState::Unstaged);
        let hunk = shown(&dir, &unstaged).remove(0);
        for now in [lines(&[(5, "FIVE\n")]), lines(&[(1, "one\nmore\n"), (9, "nine\n"), (5, "five\n")]), lines(&[])] {
            std::fs::write(dir.join("a.txt"), now).unwrap();
            assert!(matches!(whole(&dir, &unstaged, &hunk), Err(Error::HunkGone(_))));
            assert_eq!(staged_bytes(&dir, "a.txt"), lines(&[]).as_bytes());
        }
        gone(dir);
    }

    /// The pane is drawn from libgit2's diff and the patch is git's: they
    /// have to cut a file into the same hunks, or a hunk is refused that
    /// nobody changed. Many random edits of a file whose lines repeat.
    #[test]
    fn git_and_the_pane_have_the_same_hunks() {
        let dir = changed("hunk-same", "a.txt", b"", b"");
        // A fixed sequence (a linear congruential generator).
        let mut state = 7u64;
        let mut random = |below: u64| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 33) % below
        };
        for round in 0..25 {
            let before: Vec<String> = (0..120).map(|_| format!("{}\n", ["", "}", "a", "b", "  c", "d"][random(6) as usize])).collect();
            std::fs::write(dir.join("a.txt"), before.concat()).unwrap();
            run(&dir, &["add", "a.txt"]);
            let mut after = before.clone();
            for _ in 0..10 {
                let at = random(after.len() as u64) as usize;
                match random(3) {
                    0 => drop(after.remove(at)),
                    1 => after.insert(at, "}\n".into()),
                    _ => after[at] = format!("new {}\n", random(3)),
                }
            }
            std::fs::write(dir.join("a.txt"), after.concat()).unwrap();
            let unstaged = entry(&dir, "a.txt", StageState::Unstaged);
            // From the last one up, each read again from what is left.
            while let Some(hunk) = shown(&dir, &unstaged).pop() {
                whole(&dir, &unstaged, &hunk).unwrap_or_else(|e| panic!("round {round}: {e}\n{hunk:?}"));
            }
            assert_eq!(staged_bytes(&dir, "a.txt"), after.concat().as_bytes(), "round {round}");
        }
        gone(dir);
    }

    /// Stage or unstage the lines of the first hunk that are `lines`,
    /// which stand one after the other.
    fn some(dir: &Path, file: &FileStatus, lines: &[&str]) -> Result<()> {
        let hunk = shown(dir, file).remove(0);
        let at = hunk.windows(lines.len()).position(|window| window == lines).unwrap_or_else(|| panic!("{lines:?} in {hunk:#?}"));
        toggle(dir, file, &hunk, Some(at..at + lines.len()))
    }

    /// Only the picked lines move; what is not picked stays as the index
    /// has it, and the other way round when they are taken back.
    #[test]
    fn picked_lines_are_staged_and_unstaged_alone() {
        let dir = changed("lines-some", "a.txt", b"1\na\nb\n2\n", b"1\nA\nB\nnew\n2\n");
        let unstaged = entry(&dir, "a.txt", StageState::Unstaged);
        let index = || String::from_utf8(staged_bytes(&dir, "a.txt")).unwrap();
        some(&dir, &unstaged, &["+new"]).unwrap();
        assert_eq!(index(), "1\na\nb\nnew\n2\n");
        some(&dir, &unstaged, &["-b"]).unwrap();
        assert_eq!(index(), "1\na\nnew\n2\n");
        // All of it staged, then parts taken back.
        run(&dir, &["add", "a.txt"]);
        let staged = entry(&dir, "a.txt", StageState::Staged);
        some(&dir, &staged, &["+new"]).unwrap();
        assert_eq!(index(), "1\nA\nB\n2\n");
        some(&dir, &staged, &["-b", "+A"]).unwrap();
        assert_eq!(index(), "1\nb\nB\n2\n");
        gone(dir);
    }

    /// Some lines of a deleted file, and of a file staged as new: what is
    /// left is a changed file, also with a name git quotes.
    #[test]
    fn picked_lines_of_a_deleted_and_a_new_file() {
        for (round, path) in ["d.txt", &odd_name("d \"\u{e4}\" x.txt")].into_iter().enumerate() {
            let dir = changed(&format!("lines-whole-{round}"), path, b"a\nb\nc\n", b"");
            std::fs::remove_file(dir.join(path)).unwrap();
            some(&dir, &entry(&dir, path, StageState::Unstaged), &["-b"]).unwrap();
            assert_eq!(staged_bytes(&dir, path), b"a\nc\n");
            run(&dir, &["add", "-A"]);
            some(&dir, &entry(&dir, path, StageState::Staged), &["-a", "-b"]).unwrap();
            assert_eq!(staged_bytes(&dir, path), b"a\nb\n");

            let new = format!("new {path}");
            std::fs::write(dir.join(&new), "a\nb\nc\n").unwrap();
            run(&dir, &["add", "--", &new]);
            some(&dir, &entry(&dir, &new, StageState::Staged), &["+b"]).unwrap();
            assert_eq!(staged_bytes(&dir, &new), b"a\nc\n");
            gone(dir);
        }
    }

    /// A last line without a line end: what a patch can say is done,
    /// anything else is refused and the index stays.
    #[test]
    fn picked_lines_at_an_end_without_a_line_end() {
        let dir = changed("lines-end", "a.txt", b"a\nb", b"a\nb\nc");
        let unstaged = entry(&dir, "a.txt", StageState::Unstaged);
        for lines in [&["+b"][..], &["+c"]] {
            assert!(matches!(some(&dir, &unstaged, lines), Err(Error::LinesAtTheEnd(_))), "{lines:?}");
            assert_eq!(staged_bytes(&dir, "a.txt"), b"a\nb");
        }
        let hunk = shown(&dir, &unstaged).remove(0);
        let at = |text: &str| hunk.iter().position(|line| line == text).unwrap();
        toggle(&dir, &unstaged, &hunk, Some(at("-b")..at("+b") + 1)).unwrap();
        assert_eq!(staged_bytes(&dir, "a.txt"), b"a\nb\n");
        some(&dir, &unstaged, &["+c"]).unwrap();
        assert_eq!(staged_bytes(&dir, "a.txt"), b"a\nb\nc");
        gone(dir);
    }

    /// A line the pane does not show (not UTF-8) cannot be told from the
    /// picked ones: only the whole hunk.
    #[test]
    fn lines_beside_a_hidden_one_are_not_picked() {
        let dir = changed("lines-hidden", "a.txt", b"a\n", b"a\nb\n\xe4\n");
        let unstaged = entry(&dir, "a.txt", StageState::Unstaged);
        assert!(matches!(some(&dir, &unstaged, &["+b"]), Err(Error::HiddenLines(_))));
        assert_eq!(staged_bytes(&dir, "a.txt"), b"a\n");
        gone(dir);
    }

    /// Random edits, staged in random pieces until nothing is left: the
    /// index is then the file. And the same back to the committed text.
    #[test]
    fn lines_in_any_order_add_up_to_the_file() {
        let dir = changed("lines-random", "a.txt", b"", b"");
        let mut state = 11u64;
        let mut random = |below: usize| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 33) as usize % below
        };
        for round in 0..6 {
            let before: Vec<String> = (0..40).map(|_| format!("{}\n", ["", "}", "a", "b"][random(4)])).collect();
            std::fs::write(dir.join("a.txt"), before.concat()).unwrap();
            run(&dir, &["add", "a.txt"]);
            run(&dir, &["commit", "-q", "--allow-empty", "-m", "before"]);
            let mut after = before.clone();
            for _ in 0..8 {
                let at = random(after.len());
                match random(3) {
                    0 => drop(after.remove(at)),
                    1 => after.insert(at, "}\n".into()),
                    _ => after[at] = format!("new {}\n", random(3)),
                }
            }
            std::fs::write(dir.join("a.txt"), after.concat()).unwrap();
            for (state, end) in [(StageState::Unstaged, &after), (StageState::Staged, &before)] {
                // Every step takes one changed line or more: it ends.
                for _ in 0..200 {
                    let files = load_status(&dir).unwrap();
                    let Some(file) = files.iter().find(|file| file.path == "a.txt" && file.stage_state == state) else {
                        break;
                    };
                    let mut hunks = shown(&dir, file);
                    let hunk = hunks.swap_remove(random(hunks.len()));
                    let lines: Vec<usize> = (1..hunk.len()).filter(|at| hunk[*at].starts_with(['+', '-'])).collect();
                    let from = random(lines.len());
                    let to = from + random((lines.len() - from).min(3));
                    toggle(&dir, file, &hunk, Some(lines[from]..lines[to] + 1)).unwrap_or_else(|e| panic!("round {round}: {e}\n{hunk:#?}"));
                }
                assert_eq!(staged_bytes(&dir, "a.txt"), end.concat().as_bytes(), "round {round}");
            }
        }
        gone(dir);
    }

    /// A hunk or picked lines are thrown away: the file has there what
    /// the index has, the rest of it and the index stay.
    #[test]
    fn a_part_is_discarded_from_the_file_alone() {
        let all = [(2, "line 2\nnew a\nnew b\n"), (20, ""), (39, "changed 39\n")];
        let dir = changed("discard", "a.rs", lines(&[]).as_bytes(), lines(&all).as_bytes());
        let unstaged = entry(&dir, "a.rs", StageState::Unstaged);
        let on_disk = || std::fs::read_to_string(dir.join("a.rs")).unwrap();
        discard_hunk(&dir, &unstaged, &shown(&dir, &unstaged)[1], None).unwrap();
        assert_eq!(on_disk(), lines(&[all[0], all[2]]));
        let hunk = shown(&dir, &unstaged).remove(0);
        let at = hunk.iter().position(|line| line == "+new b").unwrap();
        discard_hunk(&dir, &unstaged, &hunk, Some(at..at + 1)).unwrap();
        assert_eq!(on_disk(), lines(&[(2, "line 2\nnew a\n"), all[2]]));
        assert_eq!(staged_bytes(&dir, "a.rs"), lines(&[]).as_bytes());
        // One that is not there any more: nothing is written.
        assert!(matches!(discard_hunk(&dir, &unstaged, &hunk, None), Err(Error::HunkGone(_))));
        assert_eq!(on_disk(), lines(&[(2, "line 2\nnew a\n"), all[2]]));
        gone(dir);
    }

    /// Line ends that git converts, other bytes, a last line without an
    /// end: the lines around the discarded part stay as they are on disk.
    #[test]
    fn a_discard_keeps_the_bytes_of_the_file() {
        let cases: [(&str, &str, &[u8], &[u8]); 4] = [
            ("crlf", "", b"a\r\nb\r\nc\r\n", b"a\r\nB\r\nc\r\n"),
            ("eol", "* text eol=crlf\n", b"a\r\nb\r\nc\r\n", b"a\r\nB\r\nc\r\n"),
            ("latin1", "", b"a\xe4\nb\nc", b"a\xe4\nb\xf6\nc"),
            ("no-end", "", b"a\nb", b"a\nb\nc\n"),
        ];
        for (name, attributes, before, after) in cases {
            let dir = repo(&format!("discard-{name}"));
            std::fs::write(dir.join(".gitattributes"), attributes).unwrap();
            std::fs::write(dir.join("t.txt"), before).unwrap();
            run(&dir, &["add", "."]);
            run(&dir, &["commit", "-qm", "before"]);
            std::fs::write(dir.join("t.txt"), after).unwrap();
            let unstaged = entry(&dir, "t.txt", StageState::Unstaged);
            discard_hunk(&dir, &unstaged, &shown(&dir, &unstaged)[0], None).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(std::fs::read(dir.join("t.txt")).unwrap(), before, "{name}");
            gone(dir);
        }
    }

    /// A deleted file comes back, whole or with the picked lines, and a
    /// changed mode is not discarded with a hunk.
    #[cfg(unix)]
    #[test]
    fn a_discard_of_a_deleted_file_and_beside_a_changed_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = changed("discard-mode", "a.txt", b"a\nb\nc\n", b"");
        std::fs::remove_file(dir.join("a.txt")).unwrap();
        let deleted = entry(&dir, "a.txt", StageState::Unstaged);
        let hunk = shown(&dir, &deleted).remove(0);
        let at = hunk.iter().position(|line| line == "-b").unwrap();
        discard_hunk(&dir, &deleted, &hunk, Some(at..at + 1)).unwrap();
        assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), b"b\n");
        std::fs::set_permissions(dir.join("a.txt"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let changed = entry(&dir, "a.txt", StageState::Unstaged);
        while let Some(hunk) = shown(&dir, &changed).pop() {
            discard_hunk(&dir, &changed, &hunk, None).unwrap();
        }
        assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), b"a\nb\nc\n");
        assert_eq!(std::fs::metadata(dir.join("a.txt")).unwrap().permissions().mode() & 0o111, 0o111);
        gone(dir);
    }

    /// The lines of an untracked file as the pane has them, the line
    /// above them first.
    fn shown_new(dir: &Path, file: &FileStatus) -> Vec<String> {
        let lines: Vec<String> = get_file_diff(dir, file).unwrap().lines().map(String::from).collect();
        // "+++ new file", the size, the text.
        lines[1..].to_vec()
    }

    /// Picked lines of an untracked file: the index has a file of them,
    /// the rest is a change of it. Line ends as `git add` stores them,
    /// the executable bit kept, a name with spaces and a comma.
    #[test]
    fn picked_lines_of_an_untracked_file_are_staged() {
        let dir = repo("new-lines");
        std::fs::write(dir.join(".gitattributes"), "*.dos text eol=crlf\n").unwrap();
        for (path, text, stored, rest) in [
            (odd_name("n, \"1\" \u{e4}.txt").as_str(), "a\nb\n\nc", "b\n\n", "a\nb\n\nc"),
            ("n.dos", "a\r\nb\r\nc\r\nd\r\n", "b\nc\n", "a\nb\nc\nd\n"),
        ] {
            std::fs::write(dir.join(path), text).unwrap();
            #[cfg(unix)]
            std::fs::set_permissions(dir.join(path), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            let new = entry(&dir, path, StageState::Untracked);
            toggle(&dir, &new, &shown_new(&dir, &new), Some(2..4)).unwrap();
            assert_eq!(String::from_utf8(staged_bytes(&dir, path)).unwrap(), stored);
            let staged = entry(&dir, path, StageState::Staged);
            assert_eq!(staged.status_char, 'A');
            let left = entry(&dir, path, StageState::Unstaged);
            let diff = get_file_diff(&dir, &left).unwrap();
            assert!(diff.contains("+a") && !diff.contains("new mode"), "{diff}");
            while let Some(hunk) = shown(&dir, &left).pop() {
                whole(&dir, &left, &hunk).unwrap();
            }
            assert_eq!(String::from_utf8(staged_bytes(&dir, path)).unwrap(), rest);
            assert_eq!(std::fs::read_to_string(dir.join(path)).unwrap(), text);
        }
        gone(dir);
    }

    /// Saved since it was shown, or a link: nothing is staged.
    #[test]
    fn lines_of_an_untracked_file_that_changed_are_refused() {
        let dir = repo("new-old");
        std::fs::write(dir.join("n.txt"), "a\nb\n").unwrap();
        let new = entry(&dir, "n.txt", StageState::Untracked);
        let lines = shown_new(&dir, &new);
        std::fs::write(dir.join("n.txt"), "a\nB\n").unwrap();
        assert!(matches!(toggle(&dir, &new, &lines, Some(1..2)), Err(Error::HunkGone(_))));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("n.txt", dir.join("link")).unwrap();
            let link = entry(&dir, "link", StageState::Untracked);
            assert!(matches!(toggle(&dir, &link, &shown_new(&dir, &link), Some(1..2)), Err(Error::HunkGone(_))));
        }
        assert!(!crate::git::has_staged_changes(&dir));
        gone(dir);
    }

    /// `core.autocrlf` on, as Git for Windows has it: a part staged goes
    /// into the index with LF, and the file keeps its CRLF through a
    /// part staged and a part thrown away.
    #[test]
    fn with_autocrlf_the_index_gets_lf_and_the_file_keeps_crlf() {
        let dir = repo("autocrlf");
        run(&dir, &["config", "core.autocrlf", "true"]);
        let crlf = |text: String| text.replace('\n', "\r\n");
        let on_disk = || std::fs::read_to_string(dir.join("a.rs")).unwrap();
        std::fs::write(dir.join("a.rs"), crlf(lines(&[]))).unwrap();
        run(&dir, &["add", "a.rs"]);
        run(&dir, &["commit", "-qm", "before"]);
        let all = [(2, "line 2\nnew a\nnew b\n"), (20, ""), (39, "changed 39\n")];
        std::fs::write(dir.join("a.rs"), crlf(lines(&all))).unwrap();

        let unstaged = entry(&dir, "a.rs", StageState::Unstaged);
        whole(&dir, &unstaged, &shown(&dir, &unstaged)[1]).unwrap();
        assert_eq!(staged_bytes(&dir, "a.rs"), lines(&[all[1]]).as_bytes());
        let hunk = shown(&dir, &unstaged).remove(0);
        let at = hunk.iter().position(|line| line == "+new a").unwrap();
        toggle(&dir, &unstaged, &hunk, Some(at..at + 1)).unwrap();
        assert_eq!(staged_bytes(&dir, "a.rs"), lines(&[(2, "line 2\nnew a\n"), all[1]]).as_bytes());
        assert_eq!(on_disk(), crlf(lines(&all)), "staging leaves the file alone");

        let last = shown(&dir, &unstaged).pop().unwrap();
        discard_hunk(&dir, &unstaged, &last, None).unwrap();
        assert_eq!(on_disk(), crlf(lines(&[all[0], all[1]])));
        let hunk = shown(&dir, &unstaged).remove(0);
        let at = hunk.iter().position(|line| line == "+new b").unwrap();
        discard_hunk(&dir, &unstaged, &hunk, Some(at..at + 1)).unwrap();
        assert_eq!(on_disk(), crlf(lines(&[(2, "line 2\nnew a\n"), all[1]])));

        // Lines of a new file: stored as `git add` would store them.
        std::fs::write(dir.join("n.txt"), "a\r\nb\r\n").unwrap();
        let new = entry(&dir, "n.txt", StageState::Untracked);
        toggle(&dir, &new, &shown_new(&dir, &new), Some(1..2)).unwrap();
        assert_eq!(staged_bytes(&dir, "n.txt"), b"a\n");
        gone(dir);
    }
}

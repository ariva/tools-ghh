//! What a diff says about a binary file. git only says "Binary files
//! a/x and b/x differ"; `describe_binaries` puts in its place the name,
//! and for the version before and the one after: size, date and where it
//! is from. git keeps no time of a file: for a committed version the date
//! is the commit's, for one on disk the file's modification time.

use std::path::Path;
use std::process::Command;

/// The two versions a patch compares.
pub enum BinarySides {
    /// Commits (or anything that names one). `before: None` = the parent
    /// of `after`.
    Revs { before: Option<String>, after: String },
    /// The last commit against the index.
    Staged,
    /// The index against the files on disk.
    Unstaged,
}

fn git(repo: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git").arg("-C").arg(repo).args(args).output().ok()?;
    (output.status.success()).then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// 1536 → "1.5 KB".
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut size = bytes as f64 / 1024.0;
    let mut unit = 0;
    while size >= 1024.0 && unit + 1 < UNITS.len() {
        size /= 1024.0;
        unit += 1;
    }
    format!("{size:.1} {}", UNITS[unit])
}

/// Size and modification time of a file on disk.
fn disk_meta(repo: &Path, path: &str) -> Option<(u64, Option<String>)> {
    let root = git(repo, &["rev-parse", "--show-toplevel"])?;
    let meta = std::fs::metadata(Path::new(&root).join(path)).ok()?;
    let when = meta.modified().ok().map(|time| {
        chrono::DateTime::<chrono::Local>::from(time)
            .format("%Y-%m-%d %H:%M")
            .to_string()
    });
    Some((meta.len(), when))
}

fn side_text(size: Option<u64>, date: Option<&str>, label: &str) -> String {
    let size = size.map_or("size unknown".to_string(), human_size);
    match date {
        Some(date) => format!("{size:<10} {date}   ({label})"),
        None => format!("{size:<10} ({label})"),
    }
}

/// The untracked binary file `path`, as one line.
pub fn untracked_binary(repo: &Path, path: &str) -> String {
    match disk_meta(repo, path) {
        Some((size, when)) => format!(
            "Binary file {path}\n  after   {}",
            side_text(Some(size), when.as_deref(), "on disk, untracked")
        ),
        None => format!("(binary or unreadable: {path})"),
    }
}

/// `patch` with every "Binary files … differ" line replaced by:
///
/// ```text
/// Binary file docs/logo.png
///   before  48.2 KB    2026-03-01 14:20   (commit a1b2c3d)
///   after   51.7 KB    2026-03-03 01:27   (commit 3f2a91c)
/// ```
///
/// An added file has no `before`, a deleted one no `after`. A patch
/// without a binary file comes back as it is, and costs nothing.
pub fn describe_binaries(repo: &Path, patch: String, sides: &BinarySides) -> String {
    if !patch.contains("Binary files ") {
        return patch;
    }
    // Date and short hash of a commit, asked once per side.
    let commit = |rev: &str| -> Option<(String, String)> {
        let out = git(
            repo,
            &["log", "-1", "--date=format:%Y-%m-%d %H:%M", "--format=%ad\t%h", &format!("{rev}^{{commit}}")],
        )?;
        let (date, hash) = out.split_once('\t')?;
        Some((date.to_string(), hash.to_string()))
    };
    let (before_commit, after_commit) = match sides {
        BinarySides::Revs { before, after } => (
            commit(&before.clone().unwrap_or_else(|| format!("{after}^"))),
            commit(after),
        ),
        BinarySides::Staged => (commit("HEAD"), None),
        BinarySides::Unstaged => (None, None),
    };
    let blob_size = |id: &str| -> Option<u64> {
        // All zeros: the file is not there on that side.
        if id.is_empty() || id.chars().all(|c| c == '0') {
            return None;
        }
        git(repo, &["cat-file", "-s", id])?.parse().ok()
    };
    let from_commit = |id: &str, commit: &Option<(String, String)>| {
        let (date, label) = match commit {
            Some((date, hash)) => (Some(date.as_str()), format!("commit {hash}")),
            None => (None, "commit".to_string()),
        };
        side_text(blob_size(id), date, &label)
    };

    let mut out = String::with_capacity(patch.len() + 128);
    // The blob ids of the file the lines belong to: `index a1b2..c3d4 100644`.
    let (mut old_id, mut new_id) = (String::new(), String::new());
    for line in patch.lines() {
        if line.starts_with("diff --git ") {
            old_id.clear();
            new_id.clear();
        } else if let Some(ids) = line.strip_prefix("index ") {
            let ids = ids.split(' ').next().unwrap_or("");
            if let Some((old, new)) = ids.split_once("..") {
                old_id = old.to_string();
                new_id = new.to_string();
            }
        }
        let Some(names) = (line.strip_prefix("Binary files ")).and_then(|rest| rest.strip_suffix(" differ"))
        else {
            out.push_str(line);
            out.push('\n');
            continue;
        };
        let (old_name, new_name) = names.rsplit_once(" and ").unwrap_or((names, names));
        let (added, deleted) = (old_name == "/dev/null", new_name == "/dev/null");
        let path = match deleted {
            true => old_name.strip_prefix("a/").unwrap_or(old_name),
            false => new_name.strip_prefix("b/").unwrap_or(new_name),
        };
        out.push_str(&format!("Binary file {path}\n"));
        if !added {
            let side = match sides {
                BinarySides::Unstaged => side_text(blob_size(&old_id), None, "staged, or the last commit"),
                _ => from_commit(&old_id, &before_commit),
            };
            out.push_str(&format!("  before  {side}\n"));
        }
        if !deleted {
            let disk = disk_meta(repo, path);
            let disk_date = disk.as_ref().and_then(|(_, when)| when.as_deref());
            let side = match sides {
                BinarySides::Revs { .. } => from_commit(&new_id, &after_commit),
                // The index holds the content: its size; the time is the
                // file's on disk.
                BinarySides::Staged => side_text(blob_size(&new_id), disk_date, "staged"),
                BinarySides::Unstaged => {
                    side_text(disk.as_ref().map(|(size, _)| *size), disk_date, "on disk")
                }
            };
            out.push_str(&format!("  after   {side}\n"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::refs::testing::{repo, run};

    #[test]
    fn sizes_read_like_a_file_manager_writes_them() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1023), "1023 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(human_size(3 * 1024 * 1024 * 1024), "3.0 GB");
    }

    /// A binary file added, changed and deleted in commits; staged, not
    /// staged and untracked: each time the name, the sizes, a date and
    /// where the version is from — and nothing else of the patch changes.
    #[test]
    fn binary_files_get_size_date_and_origin() {
        let dir = repo("binary");
        let write = |name: &str, bytes: usize| {
            std::fs::write(dir.join(name), vec![0u8; bytes]).unwrap();
        };
        write("logo.bin", 2048);
        std::fs::write(dir.join("words.txt"), "text\n").unwrap();
        run(&dir, &["add", "."]);
        run(&dir, &["commit", "-qm", "add logo"]);
        let added = crate::git::get_commit_diff(&dir, "HEAD").unwrap();
        assert!(added.contains("Binary file logo.bin\n  after   2.0 KB"), "{added}");
        assert!(!added.contains("  before  "), "added: no version before\n{added}");
        assert!(added.contains("(commit ") && !added.contains("Binary files "), "{added}");
        assert!(added.contains("+text"), "the text file is as it was\n{added}");

        write("logo.bin", 3 * 1024 * 1024);
        run(&dir, &["commit", "-qam", "bigger logo"]);
        let changed = crate::git::changes_text(&dir, &crate::git::ChangesOf::Commit("HEAD".into())).unwrap();
        assert!(changed.contains("  before  2.0 KB") && changed.contains("  after   3.0 MB"), "{changed}");
        let between = crate::git::changes_text(
            &dir,
            &crate::git::ChangesOf::Between("HEAD~1".into(), "HEAD".into()),
        )
        .unwrap();
        assert!(between.contains("  before  2.0 KB") && between.contains("  after   3.0 MB"), "{between}");
        // A date: 2026-11-27 16:02.
        let date = changed.lines().find(|line| line.starts_with("  after ")).unwrap();
        assert!(date.contains("-") && date.contains(":") && date.contains("(commit "), "{date}");

        // Staged, then changed again on disk, and one that is untracked.
        write("logo.bin", 100);
        run(&dir, &["add", "logo.bin"]);
        write("logo.bin", 7);
        write("new.bin", 5000);
        let files = crate::git::load_status(&dir).unwrap();
        let of = |state: crate::git::StageState, name: &str| {
            let file = (files.iter()).find(|f| f.stage_state == state && f.path == name).unwrap();
            crate::git::get_file_diff(&dir, file).unwrap()
        };
        let staged = of(crate::git::StageState::Staged, "logo.bin");
        assert!(staged.contains("  before  3.0 MB") && staged.contains("(commit "), "{staged}");
        assert!(staged.contains("  after   100 B") && staged.contains("(staged)"), "{staged}");
        let unstaged = of(crate::git::StageState::Unstaged, "logo.bin");
        assert!(unstaged.contains("  before  100 B") && unstaged.contains("  after   7 B"), "{unstaged}");
        assert!(unstaged.contains("(on disk)"), "{unstaged}");
        let untracked = of(crate::git::StageState::Untracked, "new.bin");
        assert!(untracked.contains("Binary file new.bin\n  after   4.9 KB") && untracked.contains("untracked"), "{untracked}");
        // A new binary file that is staged: no version before.
        run(&dir, &["add", "new.bin"]);
        let files_now = crate::git::load_status(&dir).unwrap();
        let new_staged = (files_now.iter())
            .find(|f| f.stage_state == crate::git::StageState::Staged && f.path == "new.bin")
            .unwrap();
        let text = crate::git::get_file_diff(&dir, new_staged).unwrap();
        assert!(text.contains("Binary file new.bin\n  after   4.9 KB") && text.contains("(staged)"), "{text}");
        assert!(!text.contains("  before  "), "{text}");
        run(&dir, &["reset", "-q", "--", "new.bin"]);
        // Row 0 of the commit list shows the three together.
        let whole = crate::git::working_tree_patch(&dir, &files).unwrap().lines.join("\n");
        assert!(whole.contains("  after   100 B") && whole.contains("  after   7 B") && whole.contains("  after   4.9 KB"), "{whole}");

        // Deleted: no version after.
        run(&dir, &["reset", "-q", "--hard"]);
        run(&dir, &["rm", "-q", "logo.bin"]);
        run(&dir, &["commit", "-qm", "no logo"]);
        let deleted = crate::git::get_commit_diff(&dir, "HEAD").unwrap();
        assert!(deleted.contains("Binary file logo.bin\n  before  3.0 MB"), "{deleted}");
        assert!(!deleted.contains("  after "), "{deleted}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

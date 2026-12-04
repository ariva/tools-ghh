//! The working tree and the index: which files are changed and how
//! (`load_status`), their counts and patches, staging and unstaging,
//! committing what is staged and amending the last commit with it.

use crate::git::error::{Error, Result};
use crate::git::models::{CommitStats, FileStatus, StageState};
use git2::Repository;
use std::path::Path;
use std::process::Command;

/// `git` for reading the working tree. It is three to twenty times faster
/// there than libgit2, which walks and stats every file on its own for
/// each reading (0.7 s per call on a repository of 100k files); `git`
/// preloads the index on several threads and keeps its caches.
///
/// `--no-optional-locks`: a reading never takes `index.lock`, so a `git`
/// command running next to ghh is not disturbed.
fn cli(repo_path: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["--no-optional-locks", "-c", "core.quotePath=false"])
        .args(args)
        .output()?;
    if !output.status.success() {
        return Err(Error::Cli(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }
    // Lossy: a path or a line that is not UTF-8 must not hide the rest.
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Uncommitted files, grouped staged, unstaged, untracked (the order
/// `git status` prints), by path inside a group. Every list of them in the
/// app, and the row 0 patch, follows this one order.
pub fn load_status(repo_path: &Path) -> Result<Vec<FileStatus>> {
    Ok(load_status_with_nested_repos(repo_path)?.0)
}

/// [`load_status`], and beside it the folders that are git repositories
/// of their own without being submodules (`StageState::NestedRepo`, path
/// with its closing `/`). They are kept apart: such a folder is no
/// uncommitted change, and a list with only that in it is a clean tree.
pub fn load_status_with_nested_repos(repo_path: &Path) -> Result<(Vec<FileStatus>, Vec<FileStatus>)> {
    let out = cli(
        repo_path,
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--untracked-files=all",
            // A rename is a deletion and a new file here, as in the diffs.
            "--no-renames",
        ],
    )?;
    let mut files = parse_status(&out);
    // Sorted last by `status_rank`.
    let first_nested = files
        .iter()
        .position(|file| file.stage_state == StageState::NestedRepo)
        .unwrap_or(files.len());
    let nested = files.split_off(first_nested);
    Ok((files, nested))
}

/// Records of `git status --porcelain=v2 -z`: `1 XY … path` for a tracked
/// file (X: index against HEAD, Y: working tree against the index, `.` =
/// same) and `? path` for an untracked one. Nested repositories come
/// last; [`load_status_with_nested_repos`] takes them out of the list.
fn parse_status(out: &str) -> Vec<FileStatus> {
    let mut files: Vec<FileStatus> = Vec::new();
    let mut push = |path: &str, stage_state, status_char| {
        files.push(FileStatus {
            path: path.to_string(),
            stage_state,
            status_char,
        })
    };
    for record in out.split('\0') {
        if let Some(path) = record.strip_prefix("? ") {
            // With every untracked file listed one by one, a directory
            // is only named when it is a repository of its own: not a
            // file to stage.
            match path.ends_with('/') {
                true => push(path, StageState::NestedRepo, 'R'),
                false => push(path, StageState::Untracked, '?'),
            }
            continue;
        }
        // "1 XY sub mH mI mW hH hI path": the path is the ninth field and
        // may hold spaces.
        // "u XY sub m1 m2 m3 mW h1 h2 h3 path": a file in conflict (a merge
        // or rebase stopped on it). Listed as not staged, marked U.
        if let Some(unmerged) = record.strip_prefix("u ") {
            if let Some(path) = unmerged.splitn(10, ' ').nth(9) {
                push(path, StageState::Unstaged, 'U');
            }
            continue;
        }
        let mut fields = record.splitn(9, ' ');
        if fields.next() != Some("1") {
            continue; // ignored (`!`), headers
        }
        let (Some(xy), Some(path)) = (fields.next(), fields.nth(6)) else {
            continue;
        };
        // A file changed on both sides gives two entries, one per side.
        // Other letters (`T`, a type change) are not listed.
        let mut xy = xy.chars();
        if let Some(index @ ('A' | 'M' | 'D')) = xy.next() {
            push(path, StageState::Staged, index);
        }
        if let Some(tree @ ('M' | 'D')) = xy.next() {
            push(path, StageState::Unstaged, tree);
        }
    }
    // Stable: git hands the records over by path already. Files in
    // conflict first: they are what has to be dealt with.
    files.sort_by_key(status_rank);
    files
}

/// `change_stats_of` on a status list read here; the tests call this one.
#[cfg(test)]
fn change_stats(repo_path: &Path) -> Result<(CommitStats, CommitStats)> {
    change_stats_of(repo_path, &load_status(repo_path)?)
}

/// Order of the groups in every list of uncommitted files: files in
/// conflict, staged, unstaged, untracked; nested repositories after them.
pub fn status_rank(file: &FileStatus) -> u8 {
    match (&file.stage_state, file.status_char) {
        (StageState::Unstaged, 'U') => 0,
        (StageState::Staged, _) => 1,
        (StageState::Unstaged, _) => 2,
        (StageState::Untracked, _) => 3,
        (StageState::NestedRepo, _) => 4,
    }
}

/// What is staged (index against HEAD) and what is not (working tree
/// against the index, untracked files as new files with their lines):
/// files by kind and lines added / deleted. `files` is the status list
/// just read ([`load_status`]): the tree is not walked again for it.
pub fn change_stats_of(
    repo_path: &Path,
    files: &[FileStatus],
) -> Result<(CommitStats, CommitStats)> {
    // An untracked file larger than this is counted as a file, not by line.
    const MAX_COUNTED_BYTES: u64 = 1024 * 1024;
    // One side of the tracked changes: the index against HEAD (`cached`)
    // or the working tree against the index.
    let side = |cached: bool| -> Result<CommitStats> {
        let mut args = vec!["diff", "--no-renames", "--no-ext-diff", "--raw", "--numstat"];
        if cached {
            args.push("--cached");
        }
        Ok(parse_raw_numstat(&cli(repo_path, &args)?))
    };
    let (staged, mut unstaged) = (side(true)?, side(false)?);
    // `git diff` does not know untracked files: they are added here, each
    // as a new file. A binary one (a NUL byte) or one that cannot be read
    // adds no lines.
    let workdir = Repository::discover(repo_path)?
        .workdir()
        .ok_or(Error::NoWorkdir)?
        .to_path_buf();
    for file in files
        .iter()
        .filter(|file| file.stage_state == StageState::Untracked)
    {
        unstaged.files_added += 1;
        let path = workdir.join(&file.path);
        if std::fs::metadata(&path).is_ok_and(|meta| meta.len() <= MAX_COUNTED_BYTES)
            && let Ok(content) = std::fs::read(&path)
            && !content.contains(&0)
        {
            unstaged.lines_inserted += content.split_inclusive(|byte| *byte == b'\n').count();
        }
    }
    Ok((staged, unstaged))
}

/// `git diff --raw --numstat`: `:mode mode hash hash STATUS\tpath` names
/// the kind of each file, `added\tdeleted\tpath` its lines (`-` = binary).
fn parse_raw_numstat(out: &str) -> CommitStats {
    let mut stats = CommitStats::default();
    for line in out.lines() {
        if let Some(raw) = line.strip_prefix(':') {
            // The status letter is the last character before the tab.
            match raw.split('\t').next().and_then(|meta| meta.chars().last()) {
                Some('A' | 'C') => stats.files_added += 1,
                Some('D') => stats.files_deleted += 1,
                _ => stats.files_modified += 1,
            }
        } else {
            // `-` (a binary file) does not parse and counts as 0 lines.
            let mut counts = line.split('\t').map(|count| count.parse::<usize>().unwrap_or(0));
            stats.lines_inserted += counts.next().unwrap_or(0);
            stats.lines_deleted += counts.next().unwrap_or(0);
        }
    }
    stats
}

/// Something is staged right now, asked of the index itself.
pub fn has_staged_changes(repo_path: &Path) -> bool {
    cli(repo_path, &["diff", "--cached", "--name-only", "--no-renames"])
        .is_ok_and(|names| !names.trim().is_empty())
}

/// Stage the whole file as it is in the working tree (`git add <path>`).
pub fn stage_file(repo_path: &Path, file: &FileStatus) -> Result<()> {
    // libgit2 would add the folder as a gitlink without `.gitmodules`.
    if file.stage_state == StageState::NestedRepo {
        return Err(Error::NestedRepo(file.path.clone()));
    }
    let repo = Repository::discover(repo_path)?;
    let mut index = repo.index()?;
    // A deleted file cannot be added: staging it means taking it out of
    // the index.
    if file.stage_state == StageState::Unstaged && file.status_char == 'D' {
        index.remove_path(std::path::Path::new(&file.path))?;
    } else {
        index.add_path(std::path::Path::new(&file.path))?;
    }
    index.write()?;
    Ok(())
}

/// What the diff pane says about a nested repository.
fn nested_repo_note(path: &str) -> String {
    let folder = path.trim_end_matches('/');
    format!(
        "{path} is a git repository of its own, not a submodule of this one.\n\
         \n\
         It is not staged as files: git could only record a pointer to its\n\
         commit, and nobody who clones this repository could follow it.\n\
         a (stage all) leaves it out.\n\
         \n\
         Space makes it a submodule: the URL comes from its remote (or is\n\
         typed), ghh asks first, and Space on the staged row takes it back.\n\
         The same in a shell:\n\
         \x20   git submodule add <url> {folder}\n\
         To leave it out for good: a line `{path}` in .gitignore.\n"
    )
}

/// Take the file out of what is staged: its index entry is put back to
/// what HEAD has (`git reset -- <path>`). The working tree is not touched.
pub fn unstage_file(repo_path: &Path, file: &FileStatus) -> Result<()> {
    let repo = Repository::discover(repo_path)?;
    match repo.head() {
        Ok(head) => {
            let commit = head.peel_to_commit()?;
            repo.reset_default(
                Some(commit.as_object()),
                std::iter::once(file.path.as_str()),
            )?;
        }
        // No commit yet, so nothing to reset to: every staged file is a
        // new one, and unstaging it is removing it from the index.
        Err(_) => {
            let mut index = repo.index()?;
            index.remove_path(std::path::Path::new(&file.path))?;
            index.write()?;
        }
    }
    Ok(())
}

/// Stage every changed, deleted and new file (`git add -A`; ignored
/// files stay out, and so does a repository inside the working tree
/// that is not a submodule).
pub fn stage_all(repo_path: &Path) -> Result<()> {
    let repo = Repository::discover(repo_path)?;
    let mut index = repo.index()?;
    // libgit2 names a folder (`inner/`) only when it is a repository of
    // its own that is not a submodule, then fails on it and stages
    // nothing. 1 skips the path; the status list leaves it out as well.
    let mut skip_nested_repos =
        |path: &Path, _: &[u8]| i32::from(path.as_os_str().as_encoded_bytes().ends_with(b"/"));
    index.add_all(["."].iter(), git2::IndexAddOption::DEFAULT, Some(&mut skip_nested_repos))?;
    index.write()?;
    Ok(())
}

/// Unstage everything: the index goes back to what HEAD has, the working
/// tree is not touched. Nothing staged: nothing is done.
pub fn unstage_all(repo_path: &Path) -> Result<()> {
    let repo = Repository::discover(repo_path)?;

    let staged_paths: Vec<String> = load_status(repo_path)?
        .into_iter()
        .filter(|file| file.stage_state == StageState::Staged)
        .map(|file| file.path)
        .collect();

    if staged_paths.is_empty() {
        return Ok(());
    }

    match repo.head() {
        Ok(head) => {
            let commit = head.peel_to_commit()?;
            repo.reset_default(Some(commit.as_object()), staged_paths.iter())?;
        }
        // No commit yet: everything in the index is a staged new file.
        Err(_) => {
            let mut index = repo.index()?;
            index.clear()?;
            index.write()?;
        }
    }

    Ok(())
}

/// The commit HEAD is at, as the fixup question shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct LastCommit {
    pub hash: String,
    pub subject: String,
    pub author: String,
    /// When it was written: "2026-03-03 01:27", as the commit list
    /// shows dates. (Not git's "2 hours ago": for a commit dated after
    /// this machine's clock that reads "in the future".)
    pub date: String,
    /// A merge commit has more than one.
    pub parents: usize,
    /// The author's email is `user.email` of this repository.
    pub mine: bool,
}

/// `None`: no commit yet.
pub fn last_commit(repo_path: &Path) -> Option<LastCommit> {
    let out = cli(
        repo_path,
        &[
            "log",
            "-1",
            "--date=format:%Y-%m-%d %H:%M",
            "--format=%H%x1f%s%x1f%an%x1f%ad%x1f%P%x1f%ae",
        ],
    )
    .ok()?;
    let fields: Vec<&str> = out.trim_end().split('\u{1f}').collect();
    let [hash, subject, author, date, parents, email] = fields[..] else {
        return None;
    };
    let me = cli(repo_path, &["config", "user.email"]).unwrap_or_default();
    Some(LastCommit {
        hash: hash.to_string(),
        subject: subject.to_string(),
        author: author.to_string(),
        date: date.to_string(),
        parents: parents.split_whitespace().count(),
        mine: me.trim() == email,
    })
}

/// Puts what is staged into the commit HEAD is at
/// (`git commit --amend --no-edit`): message, author and author date stay,
/// the hash is new. The same result as a commit followed by a fixup in
/// `git rebase -i HEAD~2`, in one step that cannot stop half-way. Through
/// the git CLI, so hooks and signing run. Returns the hash before and
/// after.
pub fn amend_staged(repo_path: &Path) -> Result<(String, String)> {
    // The hash is read before and after: the caller needs both to say
    // what happened and to take the amend back.
    let head = |repo: &Path| cli(repo, &["rev-parse", "HEAD"]).map(|out| out.trim().to_string());
    let before = head(repo_path)?;
    cli(repo_path, &["commit", "--quiet", "--amend", "--no-edit"])?;
    Ok((before, head(repo_path)?))
}

/// A new commit on HEAD holding what is staged, with `message` as it is
/// given; author and committer are the configured identity. The first
/// commit of a repository has no parent. Through libgit2, unlike
/// `amend_staged`: no hook runs and the commit is not signed.
pub fn commit_staged(repo_path: &Path, message: &str) -> Result<()> {
    let repo = Repository::discover(repo_path)?;
    let mut index = repo.index()?;
    let tree_oid = index.write_tree()?;
    let tree = repo.find_tree(tree_oid)?;
    let sig = repo.signature()?;

    // No HEAD commit yet (a new repository): a commit without parents.
    let parent_commits: Vec<git2::Commit<'_>> = match repo.head() {
        Ok(head) => vec![head.peel_to_commit()?],
        Err(_) => vec![],
    };
    let parent_refs: Vec<&git2::Commit<'_>> = parent_commits.iter().collect();

    repo.commit(Some("HEAD"), &sig, &sig, message, &tree, &parent_refs)?;
    Ok(())
}

/// The diff of one entry of the status list, for the side the entry is
/// on: staged (index against HEAD), unstaged (working tree against the
/// index), or the whole content of an untracked file as added lines.
/// An entry with nothing to show gives `(no diff for <path>)`, not an
/// error. A nested repository has no diff: it gets a few words on what
/// it is.
pub fn get_file_diff(repo_path: &Path, file: &FileStatus) -> Result<String> {
    if file.stage_state == StageState::NestedRepo {
        // A worktree of another repository (its `.git` is a file) is
        // not offered as a submodule: other words for it.
        let linked = git2::Repository::discover(repo_path)
            .ok()
            .and_then(|repo| super::submodule::linked_git_dir(repo.workdir()?, &file.path));
        return Ok(match linked {
            Some(link) => link.note(&file.path),
            None => nested_repo_note(&file.path),
        });
    }
    // A file in conflict: git's combined diff, with the conflict markers —
    // what has to be resolved. (libgit2's diff of it is two mode lines.)
    if file.status_char == 'U' {
        return cli(
            repo_path,
            &["diff", "--no-color", "--no-ext-diff", "--", file.path.as_str()],
        );
    }
    let repo = Repository::discover(repo_path)?;

    if file.stage_state == StageState::Untracked {
        let workdir = repo.workdir().ok_or(Error::NoWorkdir)?;
        let full_path = workdir.join(&file.path);
        return match std::fs::read_to_string(&full_path) {
            // git's own test for "binary": a NUL byte (such a file can
            // still be valid UTF-8).
            Ok(content) if !content.contains('\0') => {
                let mut out = format!("+++ new file: {}\n", file.path);
                for line in content.lines() {
                    out.push('+');
                    out.push_str(line);
                    out.push('\n');
                }
                Ok(out)
            }
            _ => Ok(super::binary::untracked_binary(repo_path, &file.path)),
        };
    }

    let mut diff_opts = git2::DiffOptions::new();
    diff_opts.pathspec(&file.path);

    let diff = if file.stage_state == StageState::Staged {
        // No HEAD yet: diffed against an empty tree, all of it is new.
        let head_tree = repo
            .head()
            .and_then(|h| h.peel_to_commit())
            .and_then(|c| c.tree())
            .ok();
        repo.diff_tree_to_index(head_tree.as_ref(), None, Some(&mut diff_opts))?
    } else {
        repo.diff_index_to_workdir(None, Some(&mut diff_opts))?
    };

    let mut output = patch_text(&diff)?;

    if output.is_empty() {
        output = format!("(no diff for {})", file.path);
    }

    // A binary file gets its kind, size and where its two versions are.
    let sides = match file.stage_state {
        StageState::Staged => super::binary::BinarySides::Staged,
        _ => super::binary::BinarySides::Unstaged,
    };
    Ok(super::binary::describe_binaries(repo_path, output, &sides))
}

/// A libgit2 diff as patch text, one line per line (`diff --git` headers
/// included, so `parse_diff_files` finds the files).
fn patch_text(diff: &git2::Diff) -> Result<String> {
    let mut output = String::new();
    diff.print(git2::DiffFormat::Patch, |_delta, _hunk, line| {
        let origin = line.origin();
        // A line that is not UTF-8 is left out.
        if let Ok(content) = std::str::from_utf8(line.content()) {
            let content = content.trim_end_matches('\n').trim_end_matches('\r');
            // Header lines (file, hunk) carry no marker of their own.
            if matches!(origin, '+' | '-' | ' ') {
                output.push(origin);
            }
            output.push_str(content);
            output.push('\n');
        }
        true
    })?;
    Ok(output)
}

/// Everything not committed yet as one patch: staged changes, then unstaged,
/// then untracked files as additions.
pub struct WorkingTreePatch {
    pub lines: Vec<String>,
    /// Line index where the unstaged part starts.
    pub unstaged_from: usize,
    /// Line index where the untracked part starts.
    pub untracked_from: usize,
}

/// `files` is the status list from [`load_status`]; only its untracked
/// entries are read here, the tracked changes come from the two diffs.
pub fn working_tree_patch(repo_path: &Path, files: &[FileStatus]) -> Result<WorkingTreePatch> {
    // ponytail: the patch is built in one go on the UI thread and kept in
    // memory; untracked content stops at these limits. Move to a loader
    // thread if a huge uncommitted diff ever stalls the list.
    const MAX_UNTRACKED_FILE_BYTES: u64 = 1024 * 1024;
    const MAX_PATCH_LINES: usize = 50_000;

    let repo = Repository::discover(repo_path)?;
    // The headers `parse_diff_files` reads, whatever the user's config says.
    let diff = |cached: bool| -> Result<String> {
        let mut args = vec![
            "diff",
            "--no-renames",
            "--no-color",
            "--no-ext-diff",
            "--src-prefix=a/",
            "--dst-prefix=b/",
        ];
        if cached {
            args.push("--cached");
        }
        cli(repo_path, &args)
    };
    let mut lines: Vec<String> = Vec::new();
    // A part with nothing in it gets no title line either.
    let section = |lines: &mut Vec<String>, title: &str, body: &str| {
        if !body.is_empty() {
            lines.push(format!(
                "\u{2500}\u{2500}\u{2500}\u{2500} {title} \u{2500}\u{2500}\u{2500}\u{2500}"
            ));
            lines.extend(body.lines().map(String::from));
        }
    };

    use super::binary::{BinarySides, describe_binaries};
    let staged = describe_binaries(repo_path, diff(true)?, &BinarySides::Staged);
    section(&mut lines, "Staged", &staged);
    let unstaged_from = lines.len();
    let unstaged = describe_binaries(repo_path, diff(false)?, &BinarySides::Unstaged);
    section(&mut lines, "Unstaged", &unstaged);
    let untracked_from = lines.len();

    // Untracked files: git has no diff for them, so each gets a header
    // like git's and its content as added lines.
    let workdir = repo.workdir().ok_or(Error::NoWorkdir)?;
    let mut untracked = String::new();
    for file in files
        .iter()
        .filter(|f| f.stage_state == StageState::Untracked)
    {
        untracked.push_str(&format!(
            "diff --git a/{0} b/{0}\nnew file mode 100644\n--- /dev/null\n+++ b/{0}\n",
            file.path
        ));
        let full_path = workdir.join(&file.path);
        let size = std::fs::metadata(&full_path).map(|m| m.len()).unwrap_or(0);
        if size > MAX_UNTRACKED_FILE_BYTES {
            untracked.push_str(&format!("(not shown: {size} bytes)\n"));
        } else if lines.len() + untracked.lines().count() > MAX_PATCH_LINES {
            untracked.push_str("(not shown: patch is already very long)\n");
        } else {
            match std::fs::read_to_string(&full_path) {
                Ok(content) if !content.contains('\0') => {
                    for line in content.lines() {
                        untracked.push('+');
                        untracked.push_str(line);
                        untracked.push('\n');
                    }
                }
                _ => {
                    untracked.push_str(&super::binary::untracked_binary(repo_path, &file.path));
                    untracked.push('\n');
                }
            }
        }
    }
    section(&mut lines, "Untracked", &untracked);

    Ok(WorkingTreePatch {
        lines,
        unstaged_from,
        untracked_from,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The staged changes go into the last commit: message and author
    /// stay, the hash is new, nothing else is touched. A hook that
    /// refuses leaves everything as it was.
    #[test]
    fn amend_puts_the_index_into_the_last_commit() {
        use crate::git::refs::testing::{commit, repo, run};
        let dir = repo("amend");
        commit(&dir, "n.txt", "the last one");
        let was = last_commit(&dir).unwrap();
        assert_eq!((was.subject.as_str(), was.author.as_str(), was.parents), ("the last one", "Tester", 1));
        assert!(was.mine);
        std::fs::write(dir.join("n.txt"), "forgotten\n").unwrap();
        std::fs::write(dir.join("other.txt"), "not staged\n").unwrap();
        run(&dir, &["add", "n.txt"]);

        // A pre-commit hook that says no.
        let hook = dir.join(".git/hooks/pre-commit");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, "#!/bin/sh\necho 'not like this' >&2\nexit 1\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let refused = amend_staged(&dir).unwrap_err().to_string();
        assert!(refused.contains("not like this"), "{refused}");
        assert_eq!(last_commit(&dir).unwrap().hash, was.hash);
        assert!(has_staged_changes(&dir));
        std::fs::remove_file(&hook).unwrap();

        let (before, after) = amend_staged(&dir).unwrap();
        let now = last_commit(&dir).unwrap();
        assert_eq!(before, was.hash);
        assert_eq!(after, now.hash);
        assert_ne!(before, after);
        assert_eq!((now.subject, now.author, now.parents), (was.subject, was.author, 1));
        assert!(!has_staged_changes(&dir));
        assert!(dir.join("other.txt").exists());
        let shown = cli(&dir, &["show", "HEAD:n.txt"]).unwrap();
        assert_eq!(shown, "forgotten\n");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Files by kind and lines, for what is staged and for what is not.
    #[test]
    fn change_stats_count_files_and_lines_on_both_sides() {
        let dir = std::env::temp_dir().join(format!("ghh-change-stats-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let repo = Repository::init(&dir).unwrap();
        let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
        let stage = |name: &str| {
            stage_file(
                &dir,
                &FileStatus {
                    path: name.into(),
                    stage_state: StageState::Unstaged,
                    status_char: if dir.join(name).exists() { 'M' } else { 'D' },
                },
            )
            .unwrap();
        };
        let stats = |added, modified, deleted, plus, minus| CommitStats {
            files_added: added,
            files_modified: modified,
            files_deleted: deleted,
            lines_inserted: plus,
            lines_deleted: minus,
        };

        // Before the first commit: what is staged is new.
        write("keep.txt", "1\n2\n3\n");
        write("gone.txt", "a\nb\n");
        stage("keep.txt");
        stage("gone.txt");
        let (staged, unstaged) = change_stats(&dir).unwrap();
        assert_eq!(staged, stats(2, 0, 0, 5, 0));
        assert_eq!(unstaged, CommitStats::default());
        let sig = git2::Signature::new("t", "t@t", &git2::Time::new(1_000_000, 0)).unwrap();
        let tree = repo
            .find_tree(repo.index().unwrap().write_tree().unwrap())
            .unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "c0", &tree, &[])
            .unwrap();
        assert_eq!(
            change_stats(&dir).unwrap(),
            (CommitStats::default(), CommitStats::default()),
            "clean"
        );

        // One modified (1 line changed = +1 -1, plus 1 added), one deleted,
        // one new: all staged.
        write("keep.txt", "1\ntwo\n3\n4\n");
        std::fs::remove_file(dir.join("gone.txt")).unwrap();
        write("new.txt", "x\ny\n");
        stage("keep.txt");
        stage("gone.txt");
        stage("new.txt");
        let (staged, unstaged) = change_stats(&dir).unwrap();
        assert_eq!(staged, stats(1, 1, 1, 4, 3));
        assert_eq!(unstaged, CommitStats::default());

        // Further work, not staged: a tracked file edited, a file nobody
        // added yet (counted as new, with its lines).
        write("new.txt", "x\ny\nz\n");
        write("untracked.txt", "u1\nu2\nu3\n");
        let (staged_again, unstaged) = change_stats(&dir).unwrap();
        assert_eq!(staged_again, staged, "the staged side did not move");
        assert_eq!(unstaged, stats(1, 1, 0, 4, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The status records git prints, as the lists of the app: a file
    /// changed on both sides is two entries, a path may hold spaces, a
    /// file in conflict comes first, marked U; a type change and a header
    /// are left out, groups come in order, a nested repository last. And
    /// the counts read from `git diff --raw --numstat`.
    #[test]
    fn status_records_become_the_file_list() {
        let hashes = "N... 100644 100644 100644 1111111 2222222";
        let out = [
            format!("1 MM {hashes} both sides.txt"),
            format!("1 A. {hashes} dir/new.rs"),
            format!("1 .D {hashes} gone.txt"),
            format!("1 D. {hashes} removed.txt"),
            format!("1 T. {hashes} typechange"),
            "u UU N... 100644 100644 100644 100644 1 2 3 the conflict.txt".to_string(),
            "? sub dir/untracked file.txt".to_string(),
            "? nested-repository/".to_string(),
            "# branch.head main".to_string(),
            String::new(),
        ]
        .join("\0");
        let got: Vec<(String, StageState, char)> = parse_status(&out)
            .into_iter()
            .map(|file| (file.path, file.stage_state, file.status_char))
            .collect();
        let entry = |path: &str, state, ch| (path.to_string(), state, ch);
        assert_eq!(
            got,
            [
                entry("the conflict.txt", StageState::Unstaged, 'U'),
                entry("both sides.txt", StageState::Staged, 'M'),
                entry("dir/new.rs", StageState::Staged, 'A'),
                entry("removed.txt", StageState::Staged, 'D'),
                entry("both sides.txt", StageState::Unstaged, 'M'),
                entry("gone.txt", StageState::Unstaged, 'D'),
                entry("sub dir/untracked file.txt", StageState::Untracked, '?'),
                entry("nested-repository/", StageState::NestedRepo, 'R'),
            ]
        );
        assert_eq!(
            parse_raw_numstat(
                ":100644 100644 1111111 2222222 M\ta.txt\n:000000 100644 0000000 3333333 A\tb.bin\n\
                 :100644 000000 4444444 0000000 D\tc.txt\n3\t1\ta.txt\n-\t-\tb.bin\n0\t7\tc.txt\n"
            ),
            CommitStats {
                files_added: 1,
                files_modified: 1,
                files_deleted: 1,
                lines_inserted: 3,
                lines_deleted: 8,
            }
        );
    }

    /// On a real repository: a staged rename is a deletion and a new file,
    /// untracked files in a new directory are listed one by one, and a
    /// subdirectory given as the path reads the same repository.
    #[test]
    fn status_of_a_real_repository() {
        let dir = std::env::temp_dir().join(format!("ghh-status-cli-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let git = |args: &[&str]| {
            let ok = Command::new("git").arg("-C").arg(&dir).args(args).output().unwrap();
            assert!(ok.status.success(), "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "t"]);
        git(&["config", "user.email", "t@t"]);
        // Clean, before the first commit and with nothing in it.
        assert!(load_status(&dir).unwrap().is_empty());
        std::fs::write(dir.join("old name.txt"), "1\n2\n3\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "c0"]);
        git(&["mv", "old name.txt", "new name.txt"]);
        std::fs::write(dir.join("sub/a.txt"), "a\n").unwrap();
        std::fs::write(dir.join("sub/b.txt"), "b").unwrap();
        let list = |from: &Path| -> Vec<(String, char)> {
            load_status(from)
                .unwrap()
                .into_iter()
                .map(|file| (file.path, file.status_char))
                .collect()
        };
        let expected = [
            ("new name.txt".to_string(), 'A'),
            ("old name.txt".to_string(), 'D'),
            ("sub/a.txt".to_string(), '?'),
            ("sub/b.txt".to_string(), '?'),
        ];
        assert_eq!(list(&dir), expected);
        assert_eq!(list(&dir.join("sub")), expected, "from a subdirectory");
        // Lines of untracked files: with and without a final newline.
        let (staged, unstaged) = change_stats(&dir).unwrap();
        assert_eq!((staged.files_added, staged.files_deleted), (1, 1));
        assert_eq!((unstaged.files_added, unstaged.lines_inserted), (2, 2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Timing of the working tree readings on a real repository:
    /// `GHH_BENCH_REPO=/path cargo test --release working_tree_timing -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn working_tree_timing() {
        let Ok(repo) = std::env::var("GHH_BENCH_REPO") else {
            return;
        };
        let repo = Path::new(&repo);
        for _ in 0..2 {
            let started = std::time::Instant::now();
            let files = load_status(repo).unwrap();
            let status = started.elapsed();
            let started = std::time::Instant::now();
            change_stats_of(repo, &files).unwrap();
            let stats = started.elapsed();
            let started = std::time::Instant::now();
            working_tree_patch(repo, &files).unwrap();
            let patch = started.elapsed();
            let started = std::time::Instant::now();
            crate::git::repo_snapshot(repo).unwrap();
            let snapshot = started.elapsed();
            eprintln!(
                "{} files: status {status:?}, stats {stats:?}, row 0 patch {patch:?}, watch reading {snapshot:?}",
                files.len()
            );
        }
    }

    /// Staged, unstaged and untracked changes land in one patch, in that
    /// order, each under a `diff --git` header the file parser reads.
    #[test]
    fn working_tree_patch_has_staged_unstaged_and_untracked_parts() {
        let dir = std::env::temp_dir().join(format!("ghh-worktree-patch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let repo = Repository::init(&dir).unwrap();
        let sig = git2::Signature::new("t", "t@t", &git2::Time::new(1_000_000, 0)).unwrap();
        let add = |name: &str| {
            let mut index = repo.index().unwrap();
            index.add_path(Path::new(name)).unwrap();
            index.write().unwrap();
            index.write_tree().unwrap()
        };
        std::fs::write(dir.join("staged.txt"), "one\n").unwrap();
        std::fs::write(dir.join("unstaged.txt"), "one\n").unwrap();
        add("staged.txt");
        let tree = repo.find_tree(add("unstaged.txt")).unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "c0", &tree, &[])
            .unwrap();

        std::fs::write(dir.join("staged.txt"), "one\ntwo\n").unwrap();
        add("staged.txt");
        std::fs::write(dir.join("unstaged.txt"), "changed\n").unwrap();
        std::fs::write(dir.join("new.txt"), "fresh\n").unwrap();

        let files = load_status(&dir).unwrap();
        // Grouped by state, not by path: "new.txt" sorts first by name.
        let order: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(order, ["staged.txt", "unstaged.txt", "new.txt"]);
        let patch = working_tree_patch(&dir, &files).unwrap();
        let header = |name: &str| {
            patch
                .lines
                .iter()
                .position(|l| l == &format!("diff --git a/{name} b/{name}"))
                .unwrap_or_else(|| panic!("no header for {name}: {:#?}", patch.lines))
        };
        assert!(header("staged.txt") < patch.unstaged_from);
        assert!((patch.unstaged_from..patch.untracked_from).contains(&header("unstaged.txt")));
        assert!(header("new.txt") > patch.untracked_from);
        assert!(patch.lines.contains(&"+two".to_string()));
        assert!(patch.lines.contains(&"-one".to_string()));
        assert!(patch.lines.contains(&"+fresh".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// (path, state, status letter) of every uncommitted file.
    fn listed(dir: &Path) -> Vec<(String, StageState, char)> {
        let files = load_status(dir).unwrap();
        files.into_iter().map(|f| (f.path, f.stage_state, f.status_char)).collect()
    }

    /// An empty repository with an identity to commit with.
    fn empty_repo(name: &str) -> std::path::PathBuf {
        use crate::git::refs::testing::run;
        let dir = std::env::temp_dir().join(format!("ghh-staging-git-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        run(&dir, &["init", "-q", "-b", "main"]);
        run(&dir, &["config", "user.name", "Tester"]);
        run(&dir, &["config", "user.email", "t@t"]);
        run(&dir, &["config", "commit.gpgsign", "false"]);
        dir
    }

    /// Stage all takes changed, deleted and new files; unstage all puts
    /// every one of them back where it was, and the files are untouched.
    #[test]
    fn everything_is_staged_and_unstaged_at_once() {
        use StageState::{Staged, Unstaged, Untracked};
        use crate::git::refs::testing::repo;
        let dir = repo("stage-all");
        std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
        std::fs::remove_file(dir.join("b.txt")).unwrap();
        std::fs::write(dir.join("n.txt"), "new\n").unwrap();
        let unstaged = [
            ("a.txt".to_string(), Unstaged, 'M'),
            ("b.txt".to_string(), Unstaged, 'D'),
            ("n.txt".to_string(), Untracked, '?'),
        ];
        assert_eq!(listed(&dir), unstaged);
        assert!(!has_staged_changes(&dir));
        unstage_all(&dir).unwrap();
        assert_eq!(listed(&dir), unstaged, "nothing staged: nothing to do");

        stage_all(&dir).unwrap();
        assert_eq!(
            listed(&dir),
            [
                ("a.txt".to_string(), Staged, 'M'),
                ("b.txt".to_string(), Staged, 'D'),
                ("n.txt".to_string(), Staged, 'A'),
            ]
        );
        assert!(has_staged_changes(&dir));

        unstage_all(&dir).unwrap();
        assert_eq!(listed(&dir), unstaged);
        assert!(!has_staged_changes(&dir));
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "changed\n");
        assert_eq!(std::fs::read_to_string(dir.join("n.txt")).unwrap(), "new\n");
        assert!(!dir.join("b.txt").exists());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A folder with a `.git` of its own that is not a submodule: stage
    /// all takes every file around it and leaves the folder alone.
    /// libgit2 fails on such a folder and then stages nothing at all.
    #[test]
    fn stage_all_leaves_a_nested_repository_out() {
        use StageState::Staged;
        use crate::git::refs::testing::{repo, run};
        // With a commit git would add the folder as a gitlink without
        // `.gitmodules`; without one git refuses it.
        for with_commit in [true, false] {
            let dir = repo(if with_commit { "nested-commit" } else { "nested-empty" });
            std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
            std::fs::remove_file(dir.join("b.txt")).unwrap();
            std::fs::write(dir.join("n.txt"), "new\n").unwrap();
            let inner = dir.join("inner");
            std::fs::create_dir(&inner).unwrap();
            run(&inner, &["init", "-q"]);
            std::fs::write(inner.join("x.txt"), "x\n").unwrap();
            if with_commit {
                run(&inner, &["add", "x.txt"]);
                run(
                    &inner,
                    &["-c", "user.name=T", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "commit", "-qm", "inner"],
                );
            }

            stage_all(&dir).unwrap();
            assert_eq!(
                listed(&dir),
                [
                    ("a.txt".to_string(), Staged, 'M'),
                    ("b.txt".to_string(), Staged, 'D'),
                    ("n.txt".to_string(), Staged, 'A'),
                ],
                "with_commit: {with_commit}"
            );
            let index = cli(&dir, &["ls-files", "--stage"]).unwrap();
            assert!(!index.contains("inner"), "{index}");
            assert!(inner.join("x.txt").exists() && inner.join(".git").exists());
            let _ = std::fs::remove_dir_all(dir.parent().unwrap());
        }
    }

    /// The nested repository is read beside the files, not among them:
    /// alone it leaves the tree clean. It has words instead of a diff
    /// and is refused as a file to stage.
    #[test]
    fn a_nested_repository_is_listed_apart_from_the_files() {
        use crate::git::refs::testing::{repo, run};
        let dir = repo("nested-listed");
        let inner = dir.join("libs/inner");
        std::fs::create_dir_all(&inner).unwrap();
        run(&inner, &["init", "-q"]);
        std::fs::write(inner.join("x.txt"), "x\n").unwrap();
        let nested = FileStatus {
            path: "libs/inner/".into(),
            stage_state: StageState::NestedRepo,
            status_char: 'R',
        };

        assert!(load_status(&dir).unwrap().is_empty(), "no change: a clean tree");
        let (files, repos) = load_status_with_nested_repos(&dir).unwrap();
        assert!(files.is_empty());
        assert_eq!(repos, std::slice::from_ref(&nested));

        std::fs::write(dir.join("n.txt"), "new\n").unwrap();
        let (files, repos) = load_status_with_nested_repos(&dir).unwrap();
        assert_eq!(files, load_status(&dir).unwrap());
        assert_eq!(files.len(), 1);
        assert_eq!(repos, std::slice::from_ref(&nested));
        let (_, unstaged) = change_stats_of(&dir, &files).unwrap();
        assert_eq!(unstaged.files_added, 1, "the folder is not counted as a new file");

        let note = get_file_diff(&dir, &nested).unwrap();
        assert!(note.starts_with("libs/inner/ is a git repository of its own"), "{note}");
        assert!(note.contains("git submodule add <url> libs/inner\n"), "{note}");
        assert!(note.contains("Space makes it a submodule"), "{note}");
        let refused = stage_file(&dir, &nested).unwrap_err();
        assert!(matches!(refused, Error::NestedRepo(_)), "{refused}");
        assert!(!cli(&dir, &["ls-files", "--stage"]).unwrap().contains("inner"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A registered submodule is not a nested repository to leave out:
    /// a new commit inside it is listed as a change, and stage all takes
    /// the new pointer as `git add -A` does.
    #[test]
    fn stage_all_takes_the_new_commit_of_a_submodule() {
        use StageState::{Staged, Unstaged};
        use crate::git::refs::testing::{repo, run};
        let dir = repo("submodule-pointer");
        let sub = dir.join("sub");
        std::fs::create_dir(&sub).unwrap();
        let commit_inside = |text: &str| {
            std::fs::write(sub.join("x.txt"), text).unwrap();
            run(&sub, &["add", "x.txt"]);
            run(
                &sub,
                &["-c", "user.name=T", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "commit", "-qm", text],
            );
        };
        run(&sub, &["init", "-q"]);
        commit_inside("one");
        // On a folder that is a repository already nothing is cloned.
        run(&dir, &["submodule", "--quiet", "add", "https://example.invalid/sub.git", "sub"]);
        run(&dir, &["commit", "-qm", "submodule"]);
        commit_inside("two");
        assert_eq!(listed(&dir), [("sub".to_string(), Unstaged, 'M')]);

        stage_all(&dir).unwrap();
        assert_eq!(listed(&dir), [("sub".to_string(), Staged, 'M')]);
        let head = cli(&sub, &["rev-parse", "HEAD"]).unwrap();
        let index = cli(&dir, &["ls-files", "--stage", "sub"]).unwrap();
        assert!(index.starts_with(&format!("160000 {}", head.trim())), "{index}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Before the first commit there is no HEAD to reset to: staging and
    /// unstaging, of one file and of all, work all the same.
    #[test]
    fn files_are_staged_and_unstaged_before_the_first_commit() {
        use StageState::{Staged, Untracked};
        let dir = empty_repo("unborn");
        std::fs::write(dir.join("a.txt"), "a\n").unwrap();
        std::fs::write(dir.join("b.txt"), "b\n").unwrap();
        assert_eq!(last_commit(&dir), None, "no commit yet");
        let untracked = [("a.txt".to_string(), Untracked, '?'), ("b.txt".to_string(), Untracked, '?')];
        assert_eq!(listed(&dir), untracked);

        let file = load_status(&dir).unwrap().remove(0);
        stage_file(&dir, &file).unwrap();
        assert_eq!(
            listed(&dir),
            [("a.txt".to_string(), Staged, 'A'), ("b.txt".to_string(), Untracked, '?')]
        );
        assert!(has_staged_changes(&dir));
        let staged = load_status(&dir).unwrap().remove(0);
        unstage_file(&dir, &staged).unwrap();
        assert_eq!(listed(&dir), untracked);

        stage_all(&dir).unwrap();
        assert!(listed(&dir).iter().all(|(_, state, letter)| *state == Staged && *letter == 'A'));
        unstage_all(&dir).unwrap();
        assert_eq!(listed(&dir), untracked);
        assert!(!has_staged_changes(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A commit holds what is staged and nothing else: the first one has
    /// no parent, the next one the commit before; what was not staged is
    /// still uncommitted afterwards. The message is kept whole.
    #[test]
    fn a_commit_takes_what_is_staged_and_nothing_else() {
        use crate::git::refs::testing::run;
        let dir = empty_repo("commit");
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        std::fs::write(dir.join("left.txt"), "not staged\n").unwrap();
        run(&dir, &["add", "a.txt"]);
        commit_staged(&dir, "first").unwrap();
        let first = last_commit(&dir).unwrap();
        assert_eq!((first.subject.as_str(), first.author.as_str(), first.parents), ("first", "Tester", 0));
        assert!(first.mine && first.date.len() == 16, "{first:?}");
        assert_eq!(listed(&dir), [("left.txt".to_string(), StageState::Untracked, '?')]);
        assert_eq!(cli(&dir, &["ls-tree", "--name-only", "HEAD"]).unwrap(), "a.txt\n");

        // A staged change, and a later edit of the same file that is not.
        std::fs::write(dir.join("a.txt"), "two\n").unwrap();
        run(&dir, &["add", "a.txt"]);
        std::fs::write(dir.join("a.txt"), "three\n").unwrap();
        commit_staged(&dir, "second\n\nwith a body").unwrap();
        let second = last_commit(&dir).unwrap();
        assert_eq!((second.subject.as_str(), second.parents), ("second", 1));
        assert_eq!(cli(&dir, &["log", "-1", "--format=%B"]).unwrap().trim_end(), "second\n\nwith a body");
        assert_eq!(cli(&dir, &["rev-parse", "HEAD~1"]).unwrap().trim(), first.hash);
        assert_eq!(cli(&dir, &["show", "HEAD:a.txt"]).unwrap(), "two\n", "the staged content");
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "three\n");
        assert!(!has_staged_changes(&dir));
        assert!(listed(&dir).contains(&("a.txt".to_string(), StageState::Unstaged, 'M')));

        // Somebody else's commit is said so, for the fixup question.
        run(&dir, &["commit", "-q", "--allow-empty", "--author=Other <o@o>", "-m", "theirs"]);
        let theirs = last_commit(&dir).unwrap();
        assert_eq!((theirs.author.as_str(), theirs.mine), ("Other", false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The diff pane of staging shows the side the selected entry is on:
    /// what is staged, what is not yet, or the whole of a new file.
    #[test]
    fn the_diff_of_a_file_is_the_side_its_entry_is_on() {
        use crate::git::refs::testing::{repo, run};
        let dir = repo("file-diff");
        std::fs::write(dir.join("a.txt"), "staged\n").unwrap();
        run(&dir, &["add", "a.txt"]);
        std::fs::write(dir.join("a.txt"), "edited again\n").unwrap();
        std::fs::write(dir.join("n.txt"), "fresh\nfile\n").unwrap();
        let files = load_status(&dir).unwrap();
        let diff = |state: StageState, path: &str| {
            let file = files.iter().find(|f| f.path == path && f.stage_state == state).unwrap();
            get_file_diff(&dir, file).unwrap()
        };
        let staged = diff(StageState::Staged, "a.txt");
        assert!(staged.contains("-root") && staged.contains("+staged"), "{staged}");
        assert!(!staged.contains("edited again"), "{staged}");
        let unstaged = diff(StageState::Unstaged, "a.txt");
        assert!(unstaged.contains("-staged") && unstaged.contains("+edited again"), "{unstaged}");
        assert!(!unstaged.contains("root"), "{unstaged}");
        assert_eq!(diff(StageState::Untracked, "n.txt"), "+++ new file: n.txt\n+fresh\n+file\n");
        // An entry of the list that is no longer true: said, not an error.
        let stale = FileStatus {
            path: "b.txt".into(),
            stage_state: StageState::Unstaged,
            status_char: 'M',
        };
        assert_eq!(get_file_diff(&dir, &stale).unwrap(), "(no diff for b.txt)");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

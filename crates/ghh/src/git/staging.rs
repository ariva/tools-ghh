//! The working tree and the index: which files are changed and how
//! (`load_status`), their counts and patches, staging and unstaging,
//! committing what is staged and amending the last commit with it.

use crate::git::error::{Error, Result};
use crate::git::models::{CommitStats, FileStatus, StageState};
use git2::Repository;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

/// `git` for reading the working tree. It is three to twenty times faster
/// there than libgit2, which walks and stats every file on its own for
/// each reading (0.7 s per call on a repository of 100k files); `git`
/// preloads the index on several threads and keeps its caches.
///
/// `--no-optional-locks`: a reading never takes `index.lock`, so a `git`
/// command running next to ghh is not disturbed.
pub(super) fn cli(repo_path: &Path, args: &[&str]) -> Result<String> {
    cli_with(repo_path, args, &[])
}

/// [`cli`] with `values` added to git's environment.
fn cli_with(repo_path: &Path, args: &[&str], values: &[(&str, &str)]) -> Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["--no-optional-locks", "-c", "core.quotePath=false"])
        .args(args)
        .envs(values.iter().copied())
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

/// The folders above the untracked files of `files` that hold no tracked
/// file, each with its closing `/`: what `git status` prints as one line
/// when it is the topmost such folder. "No tracked file" is asked of the
/// index, one lookup per folder; a folder inside one that has none is
/// not looked up.
pub fn untracked_folders(repo_path: &Path, files: &[FileStatus]) -> HashSet<String> {
    let mut folders = HashSet::new();
    let Ok(index) = Repository::discover(repo_path).and_then(|repo| repo.index()) else {
        return folders;
    };
    // Folders that do hold a tracked file: asked once.
    let mut tracked: HashSet<&str> = HashSet::new();
    for file in files.iter().filter(|file| file.stage_state == StageState::Untracked) {
        let mut inside_untracked = false;
        for (slash, _) in file.path.match_indices('/') {
            let folder = &file.path[..=slash];
            if inside_untracked || folders.contains(folder) {
                inside_untracked = true;
                folders.insert(folder.to_string());
            } else if !tracked.contains(folder) {
                match index.find_prefix(folder) {
                    Ok(_) => {
                        tracked.insert(folder);
                    }
                    Err(_) => {
                        inside_untracked = true;
                        folders.insert(folder.to_string());
                    }
                }
            }
        }
    }
    folders
}

/// A status list as rows, with the untracked folders folded.
#[derive(Debug, Default, PartialEq)]
pub struct FoldedStatus {
    pub rows: Vec<FileStatus>,
    /// Untracked files below each folder row, by its path.
    pub files_in: HashMap<String, usize>,
}

/// `files` as the rows of a list that folds: the untracked files below a
/// folder of `folders` are one row (`StageState::UntrackedDir`), the
/// topmost such folder as `git status` has it. Everything else stays a
/// row of its own, in the order it has.
///
/// `inside`: a folder (with its `/`) the list stands in. Only what is
/// below it is listed, and it is not a row itself: its files and the
/// folders right below it are.
pub fn fold_untracked(files: &[FileStatus], folders: &HashSet<String>, inside: Option<&str>) -> FoldedStatus {
    let base = inside.unwrap_or("");
    let mut folded = FoldedStatus::default();
    for file in files.iter().filter(|file| file.path.starts_with(base)) {
        let folder = (file.stage_state == StageState::Untracked)
            .then(|| {
                file.path[base.len()..]
                    .match_indices('/')
                    .map(|(slash, _)| &file.path[..=base.len() + slash])
                    .find(|folder| folders.contains(*folder))
            })
            .flatten();
        let Some(folder) = folder else {
            folded.rows.push(file.clone());
            continue;
        };
        // The files of one folder follow each other: the list is by path.
        if folded.rows.last().is_none_or(|row| row.path != folder || row.stage_state != StageState::UntrackedDir) {
            folded.rows.push(FileStatus {
                path: folder.to_string(),
                stage_state: StageState::UntrackedDir,
                status_char: '?',
            });
        }
        *folded.files_in.entry(folder.to_string()).or_default() += 1;
    }
    folded
}

/// What a diff pane says about an untracked folder: how many files, and
/// their names from the folder on. `files`: the status list the folder
/// row was folded from.
pub fn untracked_folder_note(folder: &str, files: &[FileStatus]) -> String {
    // A folder of thousands of files is not a text to read.
    const MAX_NAMES: usize = 500;
    let inside = || {
        files
            .iter()
            .filter(|file| file.stage_state == StageState::Untracked)
            .filter_map(|file| file.path.strip_prefix(folder))
    };
    let count = inside().count();
    let mut note = format!(
        "Untracked folder {folder}: {count} {}\n\n",
        if count == 1 { "file" } else { "files" }
    );
    for name in inside().take(MAX_NAMES) {
        note.push_str("  ");
        note.push_str(name);
        note.push('\n');
    }
    if count > MAX_NAMES {
        note.push_str(&format!("  \u{2026} and {} more\n", count - MAX_NAMES));
    }
    note
}

/// Order of the groups in every list of uncommitted files: files in
/// conflict, staged, unstaged, untracked; nested repositories after them.
pub fn status_rank(file: &FileStatus) -> u8 {
    match (&file.stage_state, file.status_char) {
        (StageState::Unstaged, 'U') => 0,
        (StageState::Staged, _) => 1,
        (StageState::Unstaged, _) => 2,
        (StageState::Untracked | StageState::UntrackedDir, _) => 3,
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
            // A file in conflict is not staged; git names it here too.
            args.extend(["--cached", "--diff-filter=u"]);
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
    // The last file in conflict: `U`, and right after it `M` when its
    // changes against ours are listed too. One file.
    let mut conflict = "";
    for line in out.lines() {
        if let Some((meta, path)) = line.strip_prefix(':').and_then(|raw| raw.split_once('\t')) {
            // The status letter is the last character before the tab.
            match meta.chars().last() {
                _ if !path.is_empty() && path == conflict => {}
                Some('U') => {
                    conflict = path;
                    stats.files_modified += 1;
                }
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

/// Every staged change (`git diff --cached`) or every change that is
/// not staged (`git diff`), as one patch. Untracked files are in neither.
pub fn changes_patch(repo_path: &Path, staged: bool) -> Result<String> {
    match staged {
        true => cli(repo_path, &["diff", "--cached"]),
        false => cli(repo_path, &["diff"]),
    }
}

/// Something is staged right now, asked of the index itself.
pub fn has_staged_changes(repo_path: &Path) -> bool {
    cli(repo_path, &["diff", "--cached", "--name-only", "--no-renames"])
        .is_ok_and(|names| !names.trim().is_empty())
}

/// Stage the whole file as it is in the working tree (`git add <path>`).
#[cfg(test)]
pub fn stage_file(repo_path: &Path, file: &FileStatus) -> Result<()> {
    IndexJob::stage_file(repo_path, file)?.wait()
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

/// Write `paths` (as the status names them) into the working tree again,
/// as the index has them: their unstaged changes are gone, a deleted file
/// is back. With `source` (a commit) as that commit has them: a file it
/// does not have is deleted. The index is not touched either way.
///
/// The caller keeps what is overwritten (`snapshot_changes`): nothing
/// here can bring it back.
pub fn restore_worktree(repo_path: &Path, source: Option<&str>, paths: &[String]) -> Result<()> {
    restore(repo_path, "--worktree", source, paths)
}

/// The file `path` is on disk as the commit `rev` has it. `false` also
/// when that cannot be found out.
pub fn worktree_has(repo_path: &Path, rev: &str, path: &str) -> bool {
    on_paths(repo_path, &["diff", "--quiet", "--no-ext-diff", rev], &[path.to_string()]).is_ok()
}

/// Make the index hold `paths` as the commit `source` has them: a file
/// it does not have leaves the index. The working tree is not touched.
pub fn restore_index(repo_path: &Path, source: &str, paths: &[String]) -> Result<()> {
    restore(repo_path, "--staged", Some(source), paths)
}

/// `git restore <side>` of `paths`: `--worktree` or `--staged`.
fn restore(repo_path: &Path, side: &str, source: Option<&str>, paths: &[String]) -> Result<()> {
    use std::io::Write;
    use std::process::Stdio;
    // The paths of the status are counted from the root of the working
    // tree, and are names, not patterns.
    let root = crate::git::worktree_root(repo_path).ok_or(Error::NoWorkdir)?;
    let mut command = Command::new("git");
    command.arg("--literal-pathspecs").arg("-C").arg(root).args(["restore", side]);
    if let Some(source) = source {
        command.arg(format!("--source={source}"));
    }
    // On its input, not as arguments: every file of a large tree may be named.
    command.args(["--pathspec-from-file=-", "--pathspec-file-nul"]);
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        // A git that has failed already closes the pipe: its own message
        // below is the error to report.
        let _ = stdin.write_all(paths.join("\0").as_bytes());
    }
    let output = child.wait_with_output()?;
    match output.status.success() {
        true => Ok(()),
        false => Err(Error::Cli(String::from_utf8_lossy(&output.stderr).trim().to_string())),
    }
}

/// `git <args> -- <paths>` from the root of the working tree. The paths
/// are names as the status has them, not patterns.
fn on_paths(repo_path: &Path, args: &[&str], paths: &[String]) -> Result<()> {
    let root = crate::git::worktree_root(repo_path).ok_or(Error::NoWorkdir)?;
    // ponytail: the paths go as arguments. The callers name rows of the
    // folded list (a folder is one path); tens of thousands of loose
    // files need `--pathspec-from-file` instead.
    let output = Command::new("git")
        .arg("--literal-pathspecs")
        .arg("-C")
        .arg(root)
        .args(args)
        .arg("--")
        .args(paths)
        .output()?;
    match output.status.success() {
        true => Ok(()),
        false => Err(Error::Cli(String::from_utf8_lossy(&output.stderr).trim().to_string())),
    }
}

/// The message of the commit that keeps deleted files.
const DELETED_MESSAGE: &str = "ghh: deleted new files";

/// The hidden ref of a delete that is under way: the commit that keeps
/// its files, from before the first file is removed until the undo
/// entry has it ([`forget_interrupted_delete`]).
fn deleting_ref(hash: &str) -> String {
    format!("refs/ghh/deleting/{hash}")
}

/// Put the untracked files `paths` (a folder with its `/`: every
/// untracked file below it) into a commit shaped like a stash, its third
/// parent the files, and name it by a hidden ref. `None`: git found no
/// untracked file there. Nothing of the repository changes: not the
/// working tree, not the index, not the stash list.
///
/// `git stash push -u` is not used: it reads the files twice and says
/// nothing meanwhile. `git add --verbose` into an index of its own
/// names every file as it is read (the count of the job), takes a third
/// of the time, and can be stopped.
fn keep_untracked(
    repo_path: &Path,
    paths: &[String],
    running: &Running,
    tx: &std::sync::mpsc::Sender<IndexStep>,
) -> Result<Option<String>> {
    let root = crate::git::worktree_root(repo_path).ok_or(Error::NoWorkdir)?;
    let git_dir = PathBuf::from(cli(&root, &["rev-parse", "--absolute-git-dir"])?.trim());
    std::fs::create_dir_all(git_dir.join("ghh"))?;
    // Per process: two ghh may delete in one repository. One that a
    // killed ghh left behind is of no use to anybody after a day.
    let index = git_dir.join("ghh").join(format!("delete-index-{}", std::process::id()));
    let day = std::time::Duration::from_secs(24 * 60 * 60);
    for stale in std::fs::read_dir(git_dir.join("ghh"))?.flatten() {
        let old = stale.metadata().and_then(|meta| meta.modified()).is_ok_and(|at| at.elapsed().is_ok_and(|age| age > day));
        if old && stale.file_name().to_string_lossy().starts_with("delete-index-") {
            let _ = std::fs::remove_file(stale.path());
        }
    }
    let _ = std::fs::remove_file(&index);
    let kept = keep_in_index(&root, &index, paths, running, tx);
    let _ = std::fs::remove_file(&index);
    kept
}

/// [`keep_untracked`] with its index file, which the caller removes.
fn keep_in_index(
    root: &Path,
    index: &Path,
    paths: &[String],
    running: &Running,
    tx: &std::sync::mpsc::Sender<IndexStep>,
) -> Result<Option<String>> {
    // A repository inside the folder is not a file to keep: git would
    // add it as a link, and `git clean` leaves it where it is.
    let nested = load_status_with_nested_repos(root)?.1;
    let mut add = Command::new("git");
    add.arg("-C").arg(root).env("GIT_INDEX_FILE", index).args(["add", "--verbose", "--"]);
    add.args(paths.iter().map(|path| format!(":(top,literal){}", path.trim_end_matches('/'))));
    add.args(nested.iter().map(|repo| format!(":(top,exclude,literal){}", repo.path.trim_end_matches('/'))));
    run_git(running, tx, add, None)?;
    // From here on git is not a child `stop` can reach: asked once more.
    if running.stopped.load(std::sync::atomic::Ordering::SeqCst) {
        return Err(Error::Cli(STOPPED.into()));
    }
    let plain = |args: &[&str]| -> Result<String> {
        let output = Command::new("git")
            .arg("-C")
            .arg(root)
            .env("GIT_INDEX_FILE", index)
            // The commits are ghh's own: no identity need be set up.
            .args(["-c", "user.name=ghh", "-c", "user.email=ghh@localhost"])
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()?;
        match output.status.success() {
            true => Ok(String::from_utf8_lossy(&output.stdout).trim().to_string()),
            false => Err(Error::Cli(String::from_utf8_lossy(&output.stderr).trim().to_string())),
        }
    };
    if plain(&["ls-files"])?.is_empty() {
        return Ok(None);
    }
    let files = plain(&["write-tree"])?;
    // A stash has the commit it was made on as its first parent, the
    // index as its second. Without a commit yet: an empty one.
    let (base, tree) = match plain(&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]) {
        Ok(head) => (head, plain(&["rev-parse", "HEAD^{tree}"])?),
        Err(_) => {
            let empty = plain(&["mktree"])?;
            (plain(&["commit-tree", &empty, "-m", "ghh: no commit yet"])?, empty)
        }
    };
    // A commit of its own: git drops a parent that is named twice.
    let index = plain(&["commit-tree", &tree, "-p", &base, "-m", "index"])?;
    let untracked = plain(&["commit-tree", &files, "-m", "untracked files"])?;
    let hash = plain(&["commit-tree", &tree, "-p", &base, "-p", &index, "-p", &untracked, "-m", DELETED_MESSAGE])?;
    plain(&["update-ref", &deleting_ref(&hash), &hash])?;
    Ok(Some(hash))
}

/// `git <args>` from the root of the working tree with `input` on its
/// standard input; what it printed.
pub(super) fn with_input(repo_path: &Path, args: &[&str], input: &[u8]) -> Result<String> {
    use std::io::Write;
    use std::process::Stdio;
    let root = crate::git::worktree_root(repo_path).ok_or(Error::NoWorkdir)?;
    let mut child = Command::new("git")
        .arg("--literal-pathspecs")
        .arg("-C")
        .arg(root)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // Written beside the reading: git answers while it still reads (a
    // hash per path), and with both pipes full neither side would go on.
    let writer = child.stdin.take().map(|mut stdin| {
        let input = input.to_vec();
        // A git that has failed already closes the pipe: its own message
        // below is the error to report.
        std::thread::spawn(move || drop(stdin.write_all(&input)))
    });
    let output = child.wait_with_output()?;
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    match output.status.success() {
        true => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        false => Err(Error::Cli(String::from_utf8_lossy(&output.stderr).trim().to_string())),
    }
}

/// Deletes that were not seen to their end, by the commits that keep
/// their files: ghh was killed after [`keep_untracked`] and before the
/// undo entry was written. Files may be removed, all or some or none.
pub fn interrupted_deletes(repo_path: &Path) -> Vec<String> {
    let refs = cli(repo_path, &["for-each-ref", "--format=%(objectname)", "refs/ghh/deleting"]).unwrap_or_default();
    refs.lines().map(String::from).collect()
}

/// The undo entry has the commit of this delete: its hidden ref goes.
pub fn forget_interrupted_delete(repo_path: &Path, hash: &str) {
    let _ = cli(repo_path, &["update-ref", "-d", &deleting_ref(hash)]);
}

/// Finish the delete an [`interrupted_deletes`] commit stands for: a
/// file of it that is still there, untracked and the same as its copy
/// in the commit, is deleted. A file that is different by now stays.
///
/// Gives the files of the commit, for the undo entry.
pub fn finish_interrupted_delete(repo_path: &Path, hash: &str) -> Result<Vec<String>> {
    let root = crate::git::worktree_root(repo_path).ok_or(Error::NoWorkdir)?;
    let kept: HashMap<String, String> = crate::git::stash_new_files(repo_path, hash).into_iter().collect();
    let status = load_status(repo_path)?;
    let there: Vec<&str> = (status.iter())
        .filter(|file| file.stage_state == StageState::Untracked)
        .map(|file| file.path.as_str())
        .filter(|path| kept.contains_key(*path))
        .collect();
    if !there.is_empty() {
        let hashes = with_input(repo_path, &["hash-object", "--stdin-paths"], there.join("\n").as_bytes())?;
        let same = |(path, now): &(&&str, &str)| kept.get(**path).map(String::as_str) == Some(*now);
        for (path, _) in there.iter().zip(hashes.lines()).filter(same) {
            match std::fs::remove_file(root.join(path)) {
                // A git that outlived ghh may be removing them too.
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
            // The folders it leaves empty go too, as `git clean -d` has it.
            for folder in Path::new(path).ancestors().skip(1).take_while(|folder| !folder.as_os_str().is_empty()) {
                if std::fs::remove_dir(root.join(folder)).is_err() {
                    break;
                }
            }
        }
    }
    let mut files: Vec<String> = kept.into_keys().collect();
    files.sort();
    Ok(files)
}

/// Delete the untracked files `paths` for good (`git clean -fd`): git
/// decides what is untracked, so a tracked or an ignored file named
/// here stays, and a repository inside the working tree too.
pub fn delete_untracked(repo_path: &Path, paths: &[String]) -> Result<()> {
    on_paths(repo_path, &["clean", "-fd", "-q"], paths)
}

/// Write the files of a [`keep_untracked`] commit again, as
/// untracked files. The third parent of a stash holds them.
///
/// File by file, never a folder: `git restore` removes what a named
/// folder holds beyond the commit, and a tracked file may have come
/// into it since the delete.
pub fn restore_deleted_untracked(repo_path: &Path, snapshot: &str) -> Result<()> {
    let files: Vec<String> = crate::git::stash_new_files(repo_path, snapshot).into_iter().map(|(path, _)| path).collect();
    restore_worktree(repo_path, Some(&format!("{snapshot}^3")), &files)
}

/// Bytes of `files` (paths from the root of the working tree) on disk.
/// A file that cannot be read counts as nothing; a link is not followed.
pub fn size_on_disk<'a>(repo_path: &Path, files: impl Iterator<Item = &'a str>) -> u64 {
    let Some(root) = crate::git::worktree_root(repo_path) else {
        return 0;
    };
    files.filter_map(|file| std::fs::symlink_metadata(root.join(file)).ok()).map(|meta| meta.len()).sum()
}

/// Stage every changed, deleted and new file (`git add -A`; ignored
/// files stay out, and so does a repository inside the working tree
/// that is not a submodule).
#[cfg(test)]
pub fn stage_all(repo_path: &Path) -> Result<()> {
    IndexJob::stage_all(repo_path, None).wait()
}

/// Unstage everything: the index goes back to what HEAD has, the working
/// tree is not touched. Nothing staged: nothing is done.
#[cfg(test)]
pub fn unstage_all(repo_path: &Path) -> Result<()> {
    IndexJob::unstage_all(repo_path, None).wait()
}

/// A change of the index that runs beside the caller: staging one file
/// or all of them and unstaging all (a `git` child, which
/// [`IndexJob::stop`] can end), unstaging one file (libgit2 on the
/// thread: no file content is read, and it cannot be stopped). The app keeps drawing meanwhile and asks with
/// [`IndexJob::take`] how far it is.
///
/// `git add` and not libgit2: it is many times faster over a large
/// tree (52 000 files: 0.5 s against 8 s), runs the clean filters a
/// shell would run (git-lfs), and a file of gigabytes can be given up.
pub struct IndexJob {
    running: std::sync::Arc<Running>,
    rx: std::sync::mpsc::Receiver<IndexStep>,
    can_stop: bool,
}

/// What the thread of an [`IndexJob`] shares with its owner.
#[derive(Default)]
struct Running {
    /// The `git` child while it works; taken out by the thread when git
    /// has closed its output, so `stop` never signals a process that is
    /// no longer this one.
    child: std::sync::Mutex<Option<std::process::Child>>,
    /// `stop` was called: no child is started after it.
    stopped: std::sync::atomic::AtomicBool,
}

/// What the thread of an [`IndexJob`] sends.
enum IndexStep {
    /// Paths git has named so far (`git add --verbose`), all together.
    Counted(usize),
    /// Done; the error when it failed. Nothing follows.
    Ended(Result<()>),
}

/// The error of a job that was stopped, between the thread and `stop`.
const STOPPED: &str = "stopped";

/// How long `stop` waits for git to take its lock file away and leave.
const STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

impl IndexJob {
    /// `git add <path>`. A deleted file is staged as deleted. A nested
    /// repository is refused before anything is started: git would add
    /// the folder as a gitlink without `.gitmodules`.
    pub fn stage_file(repo_path: &Path, file: &FileStatus) -> Result<Self> {
        if file.stage_state == StageState::NestedRepo {
            return Err(Error::NestedRepo(file.path.clone()));
        }
        // A folder is staged as stage all does it: a repository of its
        // own inside it stays out.
        if file.stage_state == StageState::UntrackedDir {
            return Ok(Self::stage_all(repo_path, Some(&file.path)));
        }
        let mut command = Command::new("git");
        // `top`: the paths of the status are counted from the root of
        // the working tree, wherever ghh was started. `literal`: a `*`
        // in a file name is that character.
        command.arg("-C").arg(repo_path).args(["add", "--"]).arg(format!(":(top,literal){}", file.path));
        Ok(Self::start(true, move |running, tx| run_git(running, tx, command, None)))
    }

    /// `git add -A` without the nested repositories. They are asked of
    /// the working tree here, not taken from a list that may be old: one
    /// that is missed would be staged as a gitlink nobody can follow.
    /// `below`: only what is in that folder (a path of the status).
    pub fn stage_all(repo_path: &Path, below: Option<&str>) -> Self {
        let repo_path = repo_path.to_path_buf();
        let below = below.map(|folder| folder.trim_end_matches('/').to_string());
        Self::start(true, move |running, tx| {
            let nested = load_status_with_nested_repos(&repo_path)?.1;
            let mut command = Command::new("git");
            command.arg("-C").arg(&repo_path).args(["add", "-A", "--verbose", "--"]);
            command.arg(match &below {
                Some(folder) => format!(":(top,literal){folder}"),
                None => ":(top)".into(),
            });
            for repo in nested {
                command.arg(format!(":(top,exclude,literal){}", repo.path.trim_end_matches('/')));
            }
            run_git(running, tx, command, None)
        })
    }

    /// `git add -u`: the changes and deletions of the files git knows,
    /// no untracked file. `below` as in [`Self::stage_all`]. A nested
    /// repository is untracked, so nothing has to be excluded here.
    pub fn stage_tracked(repo_path: &Path, below: Option<&str>) -> Self {
        let mut command = Command::new("git");
        command.arg("-C").arg(repo_path).args(["add", "-u", "--verbose", "--"]);
        command.arg(match below {
            Some(folder) => format!(":(top,literal){}", folder.trim_end_matches('/')),
            None => ":(top)".into(),
        });
        Self::start(true, move |running, tx| run_git(running, tx, command, None))
    }

    /// Delete the untracked files `paths`. With `keep` they go into a
    /// commit first ([`keep_untracked`]), whose hash is put into
    /// `snapshot` before the first file is removed; `take` counts the
    /// files as git reads them. Without: deleted for good.
    ///
    /// `stop` ends it while the files are read: nothing is deleted
    /// then. Once they are being removed it runs to its end. A delete
    /// for good cannot be stopped.
    pub fn delete_untracked(
        repo_path: &Path,
        paths: Vec<String>,
        keep: bool,
        snapshot: std::sync::Arc<std::sync::OnceLock<String>>,
    ) -> Self {
        let repo_path = repo_path.to_path_buf();
        Self::start(keep, move |running, tx| {
            if !keep {
                return delete_untracked(&repo_path, &paths);
            }
            if let Some(hash) = keep_untracked(&repo_path, &paths, running, tx)? {
                // Set once, here; and before the removal, so that an
                // error of it still leaves the commit known.
                let _ = snapshot.set(hash);
                delete_untracked(&repo_path, &paths)?;
            }
            Ok(())
        })
    }

    /// [`restore_deleted_untracked`] on the thread: the undo of a
    /// delete. Not to be stopped: a folder written by half is worse
    /// than the wait.
    pub fn restore_untracked(repo_path: &Path, snapshot: String) -> Self {
        let repo_path = repo_path.to_path_buf();
        Self::start(false, move |_, _| restore_deleted_untracked(&repo_path, &snapshot))
    }

    /// [`unstage_file`] on the thread.
    pub fn unstage_file(repo_path: &Path, file: &FileStatus) -> Self {
        let (repo_path, file) = (repo_path.to_path_buf(), file.clone());
        Self::start(false, move |_, _| unstage_file(&repo_path, &file))
    }

    /// One hunk of `file` is staged, or unstaged when the entry is a
    /// staged one (`hunks.rs`). `shown`: its lines in the diff pane;
    /// `picked`: only the changed ones among these of them.
    pub fn toggle_hunk(
        repo_path: &Path,
        file: &FileStatus,
        shown: Vec<String>,
        picked: Option<std::ops::Range<usize>>,
    ) -> Self {
        let (repo_path, file) = (repo_path.to_path_buf(), file.clone());
        Self::start(false, move |_, _| super::hunks::toggle_hunk(&repo_path, &file, &shown, picked))
    }

    /// `git reset`: the index goes back to what HEAD has. By `git`:
    /// libgit2 needs 12 s for 50 000 paths, git 0.2 s.
    ///
    /// Where the index holds more than staged changes (a conflict of a
    /// merge under way, a file added with `git add -N`) only the staged
    /// paths are reset, so those entries stay. That way is slow over
    /// tens of thousands of paths (git matches every path against every
    /// name), and rare.
    ///
    /// `below`: only what is staged in that folder (a path of the status
    /// with its `/`); the rest of the index stays.
    pub fn unstage_all(repo_path: &Path, below: Option<&str>) -> Self {
        let repo_path = repo_path.to_path_buf();
        let below = below.map(String::from);
        Self::start(true, move |running, tx| {
            let status = cli(&repo_path, &["status", "--porcelain=v2", "-z", "--untracked-files=no", "--no-renames"])?;
            let files = parse_status(&status);
            let folder = below.as_deref().unwrap_or("");
            let mut paths = Vec::new();
            for file in (files.iter())
                .filter(|file| file.stage_state == StageState::Staged && file.path.starts_with(folder))
            {
                paths.extend_from_slice(file.path.as_bytes());
                paths.push(0);
            }
            if paths.is_empty() {
                return Ok(());
            }
            // `u …`: in conflict. `1 .A …`: the index only knows of the
            // file; the list does not show such a one.
            let more_than_staged =
                status.split('\0').any(|record| record.starts_with("u ") || record.starts_with("1 .A "));
            let mut command = Command::new("git");
            if !more_than_staged {
                command.arg("-C").arg(&repo_path).args(["reset", "-q"]);
                if let Some(folder) = &below {
                    command.arg("--").arg(format!(":(top,literal){}", folder.trim_end_matches('/')));
                }
                return run_git(running, tx, command, None);
            }
            // The paths of the status are counted from the root of the
            // working tree, and are names, not patterns.
            let root = crate::git::worktree_root(&repo_path).ok_or(Error::NoWorkdir)?;
            command.arg("--literal-pathspecs").arg("-C").arg(root);
            command.args(["reset", "-q", "--pathspec-from-file=-", "--pathspec-file-nul"]);
            run_git(running, tx, command, Some(paths))
        })
    }

    /// A job that does not end until it is stopped or dropped: a git
    /// that waits for input it never gets. For tests that need the time
    /// "while it runs" to stand still.
    #[cfg(test)]
    pub fn waiting(repo_path: &Path) -> Self {
        let mut command = Command::new("git");
        command.arg("-C").arg(repo_path).args(["cat-file", "--batch"]);
        command.stdin(std::process::Stdio::piped());
        Self::start(true, move |running, tx| run_git(running, tx, command, None))
    }

    fn start(
        can_stop: bool,
        work: impl FnOnce(&Running, &std::sync::mpsc::Sender<IndexStep>) -> Result<()> + Send + 'static,
    ) -> Self {
        let running = std::sync::Arc::new(Running::default());
        let (tx, rx) = std::sync::mpsc::channel();
        let shared = std::sync::Arc::clone(&running);
        std::thread::spawn(move || {
            let result = work(&shared, &tx);
            // Nobody listens when the job was dropped: fine.
            let _ = tx.send(IndexStep::Ended(result));
        });
        Self { running, rx, can_stop }
    }

    /// What has come since the last call: the paths git has named so far
    /// (`None`: nothing new), and, once the job is done, how it ended
    /// (`None` while it still runs).
    pub fn take(&self) -> (Option<usize>, Option<Result<()>>) {
        let mut counted = None;
        loop {
            match self.rx.try_recv() {
                Ok(IndexStep::Counted(paths)) => counted = Some(paths),
                Ok(IndexStep::Ended(result)) => return (counted, Some(result)),
                Err(std::sync::mpsc::TryRecvError::Empty) => return (counted, None),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    return (counted, Some(Err(Error::Cli("staging ended without a result".into()))));
                }
            }
        }
    }

    /// Wait for the end, as the plain functions do.
    pub fn wait(self) -> Result<()> {
        loop {
            match self.rx.recv() {
                Ok(IndexStep::Counted(_)) => {}
                Ok(IndexStep::Ended(result)) => return result,
                Err(_) => return Err(Error::Cli("staging ended without a result".into())),
            }
        }
    }

    /// `stop` can end this job: it is a `git` child, not libgit2.
    pub fn can_stop(&self) -> bool {
        self.can_stop
    }

    /// End the job and wait until it is gone. git is asked to leave
    /// (SIGTERM) and not killed: it then takes `index.lock` away itself,
    /// and a lock left behind would fail every git command after it.
    /// A job that cannot be stopped is waited for.
    ///
    /// `Ok(true)`: the job had finished its work before the stop reached
    /// it. `Ok(false)`: it was stopped; git writes the index last, so
    /// nothing of the job is in it. `Err`: it failed, or did not leave
    /// in time.
    pub fn stop(self) -> Result<bool> {
        use std::sync::atomic::Ordering;
        self.running.stopped.store(true, Ordering::SeqCst);
        if let Ok(mut child) = self.running.child.lock()
            && let Some(child) = child.as_mut()
        {
            ask_to_leave(child);
        }
        let can_stop = self.can_stop;
        let until = std::time::Instant::now() + STOP_WAIT;
        loop {
            let step = match can_stop {
                true => self.rx.recv_timeout(until.saturating_duration_since(std::time::Instant::now())).ok(),
                false => self.rx.recv().ok(),
            };
            match step {
                Some(IndexStep::Counted(_)) => {}
                Some(IndexStep::Ended(Ok(()))) => return Ok(true),
                Some(IndexStep::Ended(Err(Error::Cli(said)))) if said == STOPPED => return Ok(false),
                Some(IndexStep::Ended(Err(e))) => return Err(e),
                // git did not leave in time (a filter that ignores the
                // signal): the thread is left to end by itself.
                None => return Err(Error::Cli("git did not stop in time; it may still hold index.lock".into())),
            }
        }
    }
}

impl Drop for IndexJob {
    /// A job nobody waits for any more must not go on writing the index
    /// behind the app. No waiting here: the owner that needs the lock
    /// gone calls `stop`.
    fn drop(&mut self) {
        self.running.stopped.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Ok(mut child) = self.running.child.try_lock()
            && let Some(child) = child.as_mut()
        {
            ask_to_leave(child);
        }
    }
}

/// SIGTERM: git cleans up after itself (its lock file, half-written
/// objects). Elsewhere the process can only be ended hard, and
/// `index.lock` may stay behind.
fn ask_to_leave(child: &mut std::process::Child) {
    #[cfg(unix)]
    // SAFETY: `kill` takes a pid and a signal number and touches no
    // memory. The child is not waited for yet (it is still in the
    // mutex), so the pid is its own.
    unsafe {
        libc::kill(child.id() as libc::pid_t, libc::SIGTERM);
    }
    #[cfg(not(unix))]
    let _ = child.kill();
}

/// Run `command` for an [`IndexJob`]: the child is reachable for `stop`
/// while it works. Its output is one line per path (`--verbose`) or
/// nothing; the number of lines is sent on as it grows. `input`: what
/// git reads first (a list of paths).
fn run_git(
    running: &Running,
    tx: &std::sync::mpsc::Sender<IndexStep>,
    mut command: Command,
    input: Option<Vec<u8>>,
) -> Result<()> {
    use std::io::{BufRead, Read, Write};
    use std::process::Stdio;
    use std::sync::atomic::Ordering;
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    if input.is_some() {
        command.stdin(Stdio::piped());
    }
    let (stdin, stdout, stderr) = {
        let mut slot = running.child.lock().map_err(|_| Error::Cli("staging: lock poisoned".into()))?;
        // Under the lock: `stop` either came before (nothing starts) or
        // finds the child.
        if running.stopped.load(Ordering::SeqCst) {
            return Err(Error::Cli(STOPPED.into()));
        }
        let mut child = command.spawn()?;
        // Its input only when there is something to write: the job of
        // the tests waits on an input that is never closed.
        let stdin = input.as_ref().and_then(|_| child.stdin.take());
        let pipes = (stdin, child.stdout.take(), child.stderr.take());
        *slot = Some(child);
        pipes
    };
    // What git says is read beside its output: warnings for thousands of
    // files (line endings) would fill the pipe and git would stand still.
    let (said_tx, said_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut said = Vec::new();
        if let Some(mut err) = stderr {
            let _ = err.read_to_end(&mut said);
        }
        let _ = said_tx.send(said);
    });
    // git reads the whole list before it does or says anything. A git
    // that was stopped meanwhile closes the pipe: not the error to report.
    if let (Some(mut stdin), Some(input)) = (stdin, input) {
        let _ = stdin.write_all(&input);
    }
    let mut paths = 0;
    let mut sent = std::time::Instant::now();
    for line in stdout.into_iter().flat_map(|out| std::io::BufReader::new(out).split(b'\n')) {
        if line.is_err() {
            break;
        }
        paths += 1;
        if sent.elapsed() >= std::time::Duration::from_millis(50) {
            sent = std::time::Instant::now();
            let _ = tx.send(IndexStep::Counted(paths));
        }
    }
    if paths > 0 {
        let _ = tx.send(IndexStep::Counted(paths));
    }
    // git has closed its output: it is gone or going. Out of the mutex
    // before the wait, so `stop` finds nothing to signal.
    let child = running.child.lock().ok().and_then(|mut slot| slot.take());
    let status = match child {
        Some(mut child) => child.wait()?,
        None => return Err(Error::Cli(STOPPED.into())),
    };
    match status.success() {
        true => Ok(()),
        false if running.stopped.load(Ordering::SeqCst) => Err(Error::Cli(STOPPED.into())),
        false => {
            // Not waited for without end: a filter git started may
            // outlive it and keep the pipe open.
            let said = said_rx.recv_timeout(std::time::Duration::from_millis(500)).unwrap_or_default();
            Err(Error::Cli(String::from_utf8_lossy(&said).trim().to_string()))
        }
    }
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
/// (`git commit --amend --no-edit`): message, author and both dates stay,
/// the hash is new. git alone would set the committer date to now; here
/// it is the author date, as after a move or an edit of the date: the
/// two dates of a commit ghh rewrote are the same. The same result as a commit followed by a fixup in
/// `git rebase -i HEAD~2`, in one step that cannot stop half-way. Through
/// the git CLI, so hooks and signing run. Returns the hash before and
/// after.
pub fn amend_staged(repo_path: &Path) -> Result<(String, String)> {
    // The hash is read before and after: the caller needs both to say
    // what happened and to take the amend back.
    let head = |repo: &Path| cli(repo, &["rev-parse", "HEAD"]).map(|out| out.trim().to_string());
    let before = head(repo_path)?;
    let date = cli(repo_path, &["show", "-s", "--format=%aI", "HEAD"])?;
    cli_with(repo_path, &["commit", "--quiet", "--amend", "--no-edit"], &[("GIT_COMMITTER_DATE", date.trim())])?;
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
    // NotFound: not set. Invalid: set, but empty.
    let sig = repo.signature().map_err(|e| match (e.code(), e.class()) {
        (git2::ErrorCode::NotFound, _) | (_, git2::ErrorClass::Invalid) => Error::NoIdentity,
        _ => e.into(),
    })?;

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
    // The caller that folded the row has the files for the full text.
    if file.stage_state == StageState::UntrackedDir {
        return Ok(untracked_folder_note(&file.path, &[]));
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
                if let Some(size) = super::binary::untracked_size_line(workdir, &file.path) {
                    out.push_str(&size);
                    out.push('\n');
                }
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
    Ok(super::binary::describe_files(repo_path, output, &sides))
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
            match origin {
                'F' | 'B' => output.push_str(&super::file_names::readable_names(content)),
                '+' | '-' | ' ' => {
                    output.push(origin);
                    output.push_str(content);
                }
                _ => output.push_str(content),
            }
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
///
/// `folders`: the untracked folders to fold ([`untracked_folders`]); each
/// is one section that names its files, and none of them is read.
/// `None`: every untracked file has its own section.
pub fn working_tree_patch(
    repo_path: &Path,
    files: &[FileStatus],
    folders: Option<&HashSet<String>>,
) -> Result<WorkingTreePatch> {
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

    use super::binary::{BinarySides, describe_files};
    let staged = describe_files(repo_path, diff(true)?, &BinarySides::Staged);
    section(&mut lines, "Staged", &staged);
    let unstaged_from = lines.len();
    let unstaged = describe_files(repo_path, diff(false)?, &BinarySides::Unstaged);
    section(&mut lines, "Unstaged", &unstaged);
    let untracked_from = lines.len();

    // Untracked files: git has no diff for them, so each gets a header
    // like git's and its content as added lines.
    let workdir = repo.workdir().ok_or(Error::NoWorkdir)?;
    let mut untracked = String::new();
    let rows = match folders {
        Some(folders) => fold_untracked(files, folders, None).rows,
        None => files.to_vec(),
    };
    for file in &rows {
        match file.stage_state {
            StageState::Untracked => {}
            // The header of a file, so the Files column lists the folder;
            // under it the names, which are no added lines.
            StageState::UntrackedDir => {
                untracked.push_str(&format!(
                    "diff --git a/{0} b/{0}\n--- /dev/null\n+++ b/{0}\n{1}",
                    file.path,
                    untracked_folder_note(&file.path, files)
                ));
                continue;
            }
            _ => continue,
        }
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
                    if let Some(size) = super::binary::untracked_size_line(workdir, &file.path) {
                        untracked.push_str(&size);
                        untracked.push('\n');
                    }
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

    /// git is asked about more paths than a pipe holds, and answers
    /// while it still reads them: the answer is read beside the writing.
    #[test]
    fn a_long_list_of_paths_goes_to_git_while_its_answer_is_read() {
        use crate::git::refs::testing::repo;
        let dir = repo("with-input");
        let paths = "a.txt\n".repeat(30_000);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(with_input(&dir, &["hash-object", "--stdin-paths"], paths.as_bytes())));
        let hashes = rx.recv_timeout(std::time::Duration::from_secs(30)).expect("git and ghh wait for each other");
        assert_eq!(hashes.unwrap().lines().count(), 30_000);
    }

    /// A discard takes the unstaged changes only: what is staged, other
    /// files and new files stay. The snapshot made before it puts them
    /// back, a deleted file deleted again.
    #[test]
    fn unstaged_changes_are_discarded_and_come_back_from_a_snapshot() {
        use crate::git::refs::testing::{repo, run};
        let dir = repo("discard");
        std::fs::write(dir.join("a.txt"), "staged\n").unwrap();
        run(&dir, &["add", "a.txt"]);
        std::fs::write(dir.join("a.txt"), "staged\nnot staged\n").unwrap();
        std::fs::remove_file(dir.join("b.txt")).unwrap();
        std::fs::write(dir.join("n.txt"), "new\n").unwrap();
        let states = || -> Vec<(String, StageState)> {
            load_status(&dir).unwrap().into_iter().map(|file| (file.path, file.stage_state)).collect()
        };
        let before = states();
        let snapshot = crate::git::snapshot_changes(&dir).unwrap().unwrap();

        restore_worktree(&dir, None, &["a.txt".into(), "b.txt".into()]).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "staged\n");
        assert!(dir.join("b.txt").exists(), "the deleted file is back");
        assert_eq!(
            states(),
            [("a.txt".to_string(), StageState::Staged), ("n.txt".to_string(), StageState::Untracked)]
        );

        restore_worktree(&dir, Some(&snapshot), &["a.txt".into(), "b.txt".into()]).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "staged\nnot staged\n");
        assert!(!dir.join("b.txt").exists());
        assert_eq!(states(), before);

        // A path git does not know: an error, not a silent nothing.
        assert!(restore_worktree(&dir, None, &["no-such.txt".into()]).is_err());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The staged changes go into the last commit: message and author
    /// stay, the hash is new, nothing else is touched. A hook that
    /// refuses leaves everything as it was.
    #[test]
    fn amend_puts_the_index_into_the_last_commit() {
        use crate::git::refs::testing::{commit, repo, run};
        let dir = repo("amend");
        commit(&dir, "n.txt", "the last one");
        // An author date of long ago: the fixup must not set the
        // committer date to now.
        cli_with(
            &dir,
            &["commit", "--quiet", "--amend", "--no-edit", "--date=2020-02-03T04:05:06+02:00"],
            &[("GIT_COMMITTER_DATE", "2021-01-01T00:00:00+00:00")],
        )
        .unwrap();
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
        let dates = cli(&dir, &["show", "-s", "--format=%aI|%cI", "HEAD"]).unwrap();
        assert_eq!(dates.trim(), "2020-02-03T04:05:06+02:00|2020-02-03T04:05:06+02:00");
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
        // A file in conflict is named twice and is one file.
        let conflict = ":000000 100644 0000000 0000000 U\tc.txt\n:100644 100644 4444444 0000000 M\tc.txt\n\
                        0\t0\tc.txt\n4\t0\tc.txt\n";
        let stats = parse_raw_numstat(conflict);
        assert_eq!((stats.files_modified, stats.lines_inserted), (1, 4));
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
            working_tree_patch(repo, &files, None).unwrap();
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
        let patch = working_tree_patch(&dir, &files, None).unwrap();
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
        // Its size and when it was written, then its lines.
        let untracked = diff(StageState::Untracked, "n.txt");
        let mut lines = untracked.lines();
        assert_eq!(lines.next(), Some("+++ new file: n.txt"));
        let size = lines.next().unwrap();
        assert!(size.starts_with("size 11 B (new)   on disk 20"), "{size}");
        assert_eq!(lines.collect::<Vec<_>>(), ["+fresh", "+file"]);
        // An entry of the list that is no longer true: said, not an error.
        let stale = FileStatus {
            path: "b.txt".into(),
            stage_state: StageState::Unstaged,
            status_char: 'M',
        };
        assert_eq!(get_file_diff(&dir, &stale).unwrap(), "(no diff for b.txt)");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
    /// Staging runs as a job: the paths are counted while git names
    /// them, and what git says when it fails comes back.
    #[test]
    fn an_index_job_counts_and_says_what_git_said() {
        use crate::git::refs::testing::repo;
        let dir = repo("index-job");
        for name in ["one.txt", "two.txt", "three.txt"] {
            std::fs::write(dir.join(name), "new\n").unwrap();
        }
        let job = IndexJob::stage_all(&dir, None);
        assert!(job.can_stop());
        let mut counted = 0;
        let ended = loop {
            let (paths, ended) = job.take();
            counted = paths.unwrap_or(counted);
            match ended {
                Some(ended) => break ended,
                None => std::thread::sleep(std::time::Duration::from_millis(5)),
            }
        };
        ended.unwrap();
        assert_eq!(counted, 3);
        assert_eq!(load_status(&dir).unwrap().iter().filter(|f| f.stage_state == StageState::Staged).count(), 3);

        let gone = FileStatus { path: "gone.txt".into(), stage_state: StageState::Untracked, status_char: '?' };
        let said = IndexJob::stage_file(&dir, &gone).unwrap().wait().unwrap_err().to_string();
        assert!(said.contains("gone.txt"), "{said}");

        let staged = FileStatus { path: "one.txt".into(), stage_state: StageState::Staged, status_char: 'A' };
        let job = IndexJob::unstage_file(&dir, &staged);
        assert!(!job.can_stop());
        job.wait().unwrap();
        IndexJob::unstage_all(&dir, None).wait().unwrap();
        assert!(!has_staged_changes(&dir));

        // A file the index only knows of (`git add -N`) is no staged
        // change: unstage all leaves its entry where it is.
        crate::git::refs::testing::run(&dir, &["add", "-N", "one.txt"]);
        crate::git::refs::testing::run(&dir, &["add", "two.txt"]);
        IndexJob::unstage_all(&dir, None).wait().unwrap();
        let files = load_status(&dir).unwrap();
        let state = |path: &str| files.iter().find(|f| f.path == path).map(|f| (f.stage_state.clone(), f.status_char));
        // The list does not show it: neither as new nor as staged.
        assert_eq!(state("one.txt"), None, "{files:?}");
        assert_eq!(state("two.txt"), Some((StageState::Untracked, '?')), "{files:?}");
        let known = cli(&dir, &["ls-files", "one.txt"]).unwrap();
        assert_eq!(known.trim(), "one.txt", "the index still knows of it");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A stage that is stopped in the middle (a clean filter that never
    /// comes back stands for the large file) leaves no `index.lock`:
    /// git works after it, and the file is not staged.
    #[cfg(unix)]
    #[test]
    fn a_stopped_stage_leaves_the_index_free() {
        use crate::git::refs::testing::{repo, run};
        let dir = repo("index-job-stop");
        run(&dir, &["config", "filter.slow.clean", "sleep 30; cat"]);
        std::fs::write(dir.join(".gitattributes"), "big.bin filter=slow\n").unwrap();
        std::fs::write(dir.join("big.bin"), "large\n").unwrap();
        let big = FileStatus { path: "big.bin".into(), stage_state: StageState::Untracked, status_char: '?' };
        let job = IndexJob::stage_file(&dir, &big).unwrap();
        // git is in the filter by now.
        std::thread::sleep(std::time::Duration::from_millis(300));
        let started = std::time::Instant::now();
        assert!(!job.stop().unwrap());
        assert!(started.elapsed() < STOP_WAIT, "{:?}", started.elapsed());
        assert!(!dir.join(".git/index.lock").exists());
        let files = load_status(&dir).unwrap();
        assert!(files.iter().all(|f| f.stage_state != StageState::Staged), "{files:?}");
        // The next stage is not in the way of a lock.
        std::fs::write(dir.join("small.txt"), "small\n").unwrap();
        let small = FileStatus { path: "small.txt".into(), stage_state: StageState::Untracked, status_char: '?' };
        stage_file(&dir, &small).unwrap();
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The untracked folders of a working tree: `new/` (nothing tracked
    /// in it, with folders and a repository of its own inside) and
    /// `lib/gen/` (inside a folder with a tracked file).
    fn tree_with_folders(name: &str) -> (std::path::PathBuf, Vec<FileStatus>) {
        use crate::git::refs::testing::{commit, repo, run};
        let dir = repo(name);
        std::fs::create_dir_all(dir.join("new/sub/deep")).unwrap();
        std::fs::create_dir_all(dir.join("new/inner")).unwrap();
        std::fs::create_dir_all(dir.join("lib/gen")).unwrap();
        commit(&dir, "lib/t.txt", "tracked in lib");
        run(&dir.join("new/inner"), &["init", "-q"]);
        for file in ["new/a.txt", "new/sub/c.txt", "new/sub/deep/d.txt", "new/inner/i.txt", "lib/n.txt", "lib/gen/x.txt", "loose.txt"] {
            std::fs::write(dir.join(file), format!("{file}\n")).unwrap();
        }
        let (mut files, nested) = load_status_with_nested_repos(&dir).unwrap();
        files.extend(nested);
        (dir, files)
    }

    fn rows(folded: &FoldedStatus) -> Vec<(&str, StageState)> {
        folded.rows.iter().map(|file| (file.path.as_str(), file.stage_state.clone())).collect()
    }

    /// The fold is `git status` without `--untracked-files=all`: the
    /// topmost folder git knows no file of is one row. Inside a folder
    /// the same, one level down. A repository of its own stays its own
    /// row; a file staged in a folder ends the fold of that folder.
    #[test]
    fn untracked_folders_fold_as_git_status_names_them() {
        use StageState::{NestedRepo, Staged, Untracked, UntrackedDir};
        let (dir, files) = tree_with_folders("fold");
        let folders = untracked_folders(&dir, &files);
        let mut named: Vec<&str> = folders.iter().map(String::as_str).collect();
        named.sort_unstable();
        assert_eq!(named, ["lib/gen/", "new/", "new/sub/", "new/sub/deep/"]);

        let top = fold_untracked(&files, &folders, None);
        assert_eq!(
            rows(&top),
            [
                ("lib/gen/", UntrackedDir),
                ("lib/n.txt", Untracked),
                ("loose.txt", Untracked),
                ("new/", UntrackedDir),
                ("new/inner/", NestedRepo),
            ]
        );
        assert_eq!((top.files_in["new/"], top.files_in["lib/gen/"]), (3, 1));
        // What git itself prints.
        let git = cli(&dir, &["status", "--porcelain", "--untracked-files=normal"]).unwrap();
        for folder in ["?? lib/gen/", "?? new/"] {
            assert!(git.lines().any(|line| line == folder), "{folder} in:\n{git}");
        }

        let inside = fold_untracked(&files, &folders, Some("new/"));
        assert_eq!(
            rows(&inside),
            [("new/a.txt", Untracked), ("new/sub/", UntrackedDir), ("new/inner/", NestedRepo)]
        );
        assert_eq!(inside.files_in["new/sub/"], 2);
        let deeper = fold_untracked(&files, &folders, Some("new/sub/"));
        assert_eq!(rows(&deeper), [("new/sub/c.txt", Untracked), ("new/sub/deep/", UntrackedDir)]);

        // No folders known: nothing folds.
        assert_eq!(fold_untracked(&files, &HashSet::new(), None).rows, files);

        let a = files.iter().find(|file| file.path == "new/a.txt").unwrap();
        stage_file(&dir, a).unwrap();
        let (mut files, nested) = load_status_with_nested_repos(&dir).unwrap();
        files.extend(nested);
        let folders = untracked_folders(&dir, &files);
        assert!(!folders.contains("new/") && folders.contains("new/sub/"));
        let top = fold_untracked(&files, &folders, None);
        assert_eq!(rows(&top)[0], ("new/a.txt", Staged));
        assert!(rows(&top).contains(&("new/sub/", UntrackedDir)), "{:?}", rows(&top));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Stage all and unstage all for one folder touch nothing outside
    /// it; the row of a folder is staged the same way, without the
    /// repository inside it.
    #[test]
    fn a_folder_is_staged_and_unstaged_alone() {
        let (dir, files) = tree_with_folders("fold-stage");
        let staged = |dir: &Path| -> Vec<String> {
            (load_status(dir).unwrap().into_iter())
                .filter(|file| file.stage_state == StageState::Staged)
                .map(|file| file.path)
                .collect()
        };
        let loose = files.iter().find(|file| file.path == "loose.txt").unwrap();
        stage_file(&dir, loose).unwrap();

        let row = FileStatus { path: "new/".into(), stage_state: StageState::UntrackedDir, status_char: '?' };
        stage_file(&dir, &row).unwrap();
        assert_eq!(staged(&dir), ["loose.txt", "new/a.txt", "new/sub/c.txt", "new/sub/deep/d.txt"]);

        IndexJob::unstage_all(&dir, Some("new/sub/")).wait().unwrap();
        assert_eq!(staged(&dir), ["loose.txt", "new/a.txt"]);
        IndexJob::stage_all(&dir, Some("new/sub/")).wait().unwrap();
        IndexJob::unstage_all(&dir, Some("new/")).wait().unwrap();
        assert_eq!(staged(&dir), ["loose.txt"], "outside the folder: still staged");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Stage tracked takes changed and deleted files and leaves the new
    /// ones where they are; with a folder, only what is below it.
    #[test]
    fn the_changed_files_are_staged_without_the_new_ones() {
        use StageState::{Staged, Unstaged, Untracked};
        use crate::git::refs::testing::{commit, repo};
        let dir = repo("stage-tracked");
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        commit(&dir, "lib/t.txt", "tracked in lib");
        std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
        std::fs::remove_file(dir.join("b.txt")).unwrap();
        std::fs::write(dir.join("lib/t.txt"), "changed\n").unwrap();
        std::fs::write(dir.join("lib/n.txt"), "new\n").unwrap();
        std::fs::write(dir.join("n.txt"), "new\n").unwrap();

        IndexJob::stage_tracked(&dir, Some("lib/")).wait().unwrap();
        assert_eq!(
            listed(&dir),
            [
                ("lib/t.txt".to_string(), Staged, 'M'),
                ("a.txt".to_string(), Unstaged, 'M'),
                ("b.txt".to_string(), Unstaged, 'D'),
                ("lib/n.txt".to_string(), Untracked, '?'),
                ("n.txt".to_string(), Untracked, '?'),
            ],
            "only what git knows in lib/"
        );

        IndexJob::stage_tracked(&dir, None).wait().unwrap();
        assert_eq!(
            listed(&dir),
            [
                ("a.txt".to_string(), Staged, 'M'),
                ("b.txt".to_string(), Staged, 'D'),
                ("lib/t.txt".to_string(), Staged, 'M'),
                ("lib/n.txt".to_string(), Untracked, '?'),
                ("n.txt".to_string(), Untracked, '?'),
            ]
        );
        assert_eq!(std::fs::read_to_string(dir.join("n.txt")).unwrap(), "new\n");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The patch of row 0 with the folders folded: one section a folder,
    /// which names its files and holds none of their lines.
    #[test]
    fn the_working_tree_patch_names_the_files_of_a_folded_folder() {
        let (dir, files) = tree_with_folders("fold-patch");
        let folders = untracked_folders(&dir, &files);
        let patch = working_tree_patch(&dir, &files, Some(&folders)).unwrap().lines;
        let at = patch.iter().position(|line| line == "diff --git a/new/ b/new/").expect("a section for new/");
        assert_eq!(patch[at + 1..at + 4], ["--- /dev/null", "+++ b/new/", "Untracked folder new/: 3 files"]);
        assert!(patch.iter().any(|line| line == "  sub/deep/d.txt"));
        assert!(patch.iter().any(|line| line == "diff --git a/lib/n.txt b/lib/n.txt"), "a file alone keeps its own");
        assert!(!patch.iter().any(|line| line.contains("b/new/a.txt") || line == "+new/a.txt"));
        let sections = crate::app::models::parse_diff_files(&patch);
        let paths: Vec<&str> = sections.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["lib/gen/", "lib/n.txt", "loose.txt", "new/"]);
        assert_eq!((sections[3].additions, sections[3].deletions), (0, 0));

        // Not folded: every file has its section, as before.
        let all = working_tree_patch(&dir, &files, None).unwrap().lines;
        assert!(all.iter().any(|line| line == "diff --git a/new/a.txt b/new/a.txt"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The names of a folder with more files than a pane is good for
    /// stop, and say how many are left out.
    #[test]
    fn a_folder_note_stops_after_500_names() {
        let files: Vec<FileStatus> = (0..600)
            .map(|n| FileStatus { path: format!("big/f{n:03}"), stage_state: StageState::Untracked, status_char: '?' })
            .collect();
        let note = untracked_folder_note("big/", &files);
        assert!(note.starts_with("Untracked folder big/: 600 files\n\n  f000\n"), "{note}");
        assert!(note.ends_with("  f499\n  \u{2026} and 100 more\n"), "{note}");
        assert_eq!(untracked_folder_note("one/", &files[..0]).lines().next(), Some("Untracked folder one/: 0 files"));
    }
}

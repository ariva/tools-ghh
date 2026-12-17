//! What is staged put into any commit of the checked-out branch. Ticket
//! G-0069.
//!
//! The staged change is the step from the tree of HEAD to the tree of the
//! index. It is made in the tree of the commit and of every commit above
//! it, file by file as a merge does, and the commits are written anew in
//! the object store. At HEAD the result is the index itself: once the
//! branch is moved nothing is staged any more. The index, the files and
//! what is not staged are never touched, and nothing can stop half-way.
//! Each commit gets the content `git rebase --autosquash` would give it.

use crate::git::error::{Error, Result};
use crate::git::raw_commit::RawCommit;
use git2::build::TreeUpdateBuilder;
use git2::{FileMode, Oid, Repository, Tree};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The question can be asked: the staged change fits.
#[derive(Debug, PartialEq, Eq)]
pub struct StagedFit {
    /// Files staged.
    pub files: usize,
    /// Commits above the one asked about; each gets a new hash.
    pub above: usize,
}

/// What [`put_staged_into`] did.
#[derive(Debug)]
pub struct PutInto {
    /// The commit with the changes in it.
    pub commit: String,
    /// `HEAD` now.
    pub head: String,
}

/// A file of a tree: mode and blob.
type Entry = Option<(i32, Oid)>;

/// What the files of the changes are in one commit afterwards, in their
/// order; `None`: as they were there. Shared by the commits that have the
/// same versions of them, which are most.
type Files = std::rc::Rc<Vec<Option<Entry>>>;

/// One staged file, as HEAD and as the index have it.
struct Change {
    path: PathBuf,
    old: Entry,
    new: Entry,
}

struct Plan {
    head: Oid,
    changes: Vec<Change>,
    /// The commit and all that have it below them, newest first, with
    /// what each gets. `None`: the tree of the index, as it is at HEAD.
    commits: Vec<(Oid, Option<Files>)>,
    index: Oid,
}

/// Whether what is staged fits into the commit `target`, and what would
/// be rewritten. Moves nothing.
pub fn staged_fits(repo_path: &Path, target: &str) -> Result<StagedFit> {
    let plan = plan(&Repository::discover(repo_path)?, repo_path, target)?;
    Ok(StagedFit { files: plan.changes.len(), above: plan.commits.len() - 1 })
}

/// Put what is staged into the commit `target`. Message, people and dates
/// of every commit stay. `head`: where `HEAD` was when the user was asked;
/// the branch moves only from there. No hook runs and the rewritten
/// commits are not signed, as after an edit.
pub fn put_staged_into(repo_path: &Path, target: &str, head: &str) -> Result<PutInto> {
    let repo = Repository::discover(repo_path)?;
    let plan = plan(&repo, repo_path, target)?;
    if plan.head.to_string() != head {
        return Err(Error::HeadMoved);
    }
    let mut copies: HashMap<Oid, Oid> = HashMap::new();
    // Oldest first: a commit can only be written after its parents.
    for (old, files) in plan.commits.iter().rev() {
        let tree = match files {
            Some(files) => with_files(&repo, &repo.find_commit(*old)?.tree()?, &plan.changes, files)?,
            None => plan.index,
        };
        let mut commit = RawCommit::read(&repo, *old)?;
        commit.move_onto(&copies);
        commit.set_tree(tree);
        commit.unsign();
        copies.insert(*old, commit.write(&repo)?);
    }
    let (commit, new_head) = (copies[&plan.commits[plan.commits.len() - 1].0], copies[&plan.head]);
    let head = repo.head()?;
    if head.is_branch() {
        let name = std::str::from_utf8(head.name_bytes()).map_err(|_| Error::HeadRefName)?;
        // Refused by git when the branch is somewhere else by now.
        repo.reference_matching(name, new_head, true, plan.head, "ghh: put staged changes into a commit")?;
    } else {
        repo.set_head_detached(new_head)?;
    }
    Ok(PutInto { commit: commit.to_string(), head: new_head.to_string() })
}

fn plan(repo: &Repository, repo_path: &Path, target: &str) -> Result<Plan> {
    let target = repo.revparse_single(target).map_err(|_| Error::CommitNotFound(target.to_string()))?.peel_to_commit()?;
    let short = |id: Oid| id.to_string()[..7].to_string();
    if target.parent_count() > 1 {
        return Err(Error::PutIntoMerge(short(target.id())));
    }
    let head = repo.head()?.peel_to_commit()?;
    let head_tree = head.tree()?;
    // Written by git itself: it knows every kind of index.
    let index = super::staging::cli(repo_path, &["write-tree"])?;
    let index = repo.find_tree(Oid::from_str(index.trim())?)?;
    let changes = changes(repo, &head_tree, &index)?;
    if changes.is_empty() {
        return Err(Error::NothingStaged);
    }

    let chain = chain_above(repo_path, target.id(), head.id())?;

    let mut merged = HashMap::new();
    let mut known: HashMap<Vec<Entry>, Files> = HashMap::new();
    let mut commits: Vec<(Oid, Option<Files>)> = Vec::with_capacity(chain.len());
    // The commits that cannot take the change, with the file that says no.
    let mut refused: HashMap<Oid, &Path> = HashMap::new();
    for id in chain {
        let tree = repo.find_commit(id)?.tree()?;
        if tree.id() == head_tree.id() {
            commits.push((id, None));
            continue;
        }
        let ours = changes.iter().map(|change| entry(&tree, &change.path)).collect::<Result<Vec<_>>>()?;
        // A file that is not there can have a file in the place of its
        // folder: that is in no entry, so it is looked at each time.
        let files = match known.get(&ours) {
            Some(files) if !ours.contains(&None) => Ok(files.clone()),
            _ => files_after(repo, &tree, &changes, &ours, &mut merged)?.map(|files| {
                let files = Files::new(files);
                known.insert(ours, files.clone());
                files
            }),
        };
        match files {
            // The target has all of it already: a later commit took it out.
            Ok(files) if id != target.id() || files.iter().any(Option::is_some) => commits.push((id, Some(files))),
            Ok(_) => drop(refused.insert(id, &changes[0].path)),
            Err(path) => drop(refused.insert(id, path)),
        }
    }
    if !refused.is_empty() {
        return Err(in_the_way(repo, target.id(), &commits, &refused)?);
    }
    Ok(Plan { head: head.id(), changes, commits, index: index.id() })
}

/// The error that names the commit in the way: the oldest that takes the
/// change while a parent of it does not. It brought what the change builds
/// on. A merge only when there is no other: it has a side that lacks the
/// lines, and the commit that wrote them is on its other side.
fn in_the_way(repo: &Repository, target: Oid, fitting: &[(Oid, Option<Files>)], refused: &HashMap<Oid, &Path>) -> Result<Error> {
    let mut found: Option<(git2::Commit, &Path)> = None;
    for (id, _) in fitting.iter().rev() {
        let commit = repo.find_commit(*id)?;
        let Some(path) = commit.parent_ids().find_map(|parent| refused.get(&parent).copied()) else {
            continue;
        };
        let merge = commit.parent_count() > 1;
        if !merge || found.is_none() {
            found = Some((commit, path));
        }
        if !merge {
            break;
        }
    }
    let (by, path) = found.map_or((String::new(), Path::new("")), |(commit, path)| {
        let subject = String::from_utf8_lossy(commit.summary_bytes().unwrap_or(b"")).into_owned();
        (format!("{} \"{subject}\"", &commit.id().to_string()[..7]), path)
    });
    Ok(Error::DoesNotFit { target: target.to_string()[..7].to_string(), path: path.display().to_string(), by })
}

/// `target` and the commits up to `head` that have it below them, newest
/// first. A side branch merged in above that does not have it is not in
/// it: it stays as it is. Asked of git: libgit2 would sort the whole
/// history for it (29 s on linux, for a commit with one above it).
fn chain_above(repo_path: &Path, target: Oid, head: Oid) -> Result<Vec<Oid>> {
    let (target_hash, head_hash) = (target.to_string(), head.to_string());
    if !super::is_ancestor(repo_path, &target_hash, &head_hash) {
        return Err(Error::NotInBranchHistory(target_hash[..7].to_string()));
    }
    let range = format!("{target_hash}..{head_hash}");
    let above = super::staging::cli(repo_path, &["rev-list", "--topo-order", "--ancestry-path", &range])?;
    let above = above.lines().map(|hash| Ok(Oid::from_str(hash)?));
    above.chain(std::iter::once(Ok(target))).collect()
}

/// The files that differ between HEAD and the index.
fn changes(repo: &Repository, head: &Tree, index: &Tree) -> Result<Vec<Change>> {
    // A file that became a link is one change, not two.
    let mut options = git2::DiffOptions::new();
    options.include_typechange(true);
    let diff = repo.diff_tree_to_tree(Some(head), Some(index), Some(&mut options))?;
    let paths = diff.deltas().filter_map(|delta| delta.new_file().path().or(delta.old_file().path()).map(Path::to_path_buf));
    paths.map(|path| Ok(Change { old: entry(head, &path)?, new: entry(index, &path)?, path })).collect()
}

fn entry(tree: &Tree, path: &Path) -> Result<Entry> {
    match tree.get_path(path) {
        Ok(entry) => Ok(Some((entry.filemode(), entry.id()))),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// `tree` with the files of the changes as `files` has them.
fn with_files(repo: &Repository, tree: &Tree, changes: &[Change], files: &Files) -> Result<Oid> {
    let mut update = TreeUpdateBuilder::new();
    for (change, file) in changes.iter().zip(files.iter()) {
        let path = git_path(&change.path);
        match file {
            Some(Some((mode, id))) => update.upsert(path, *id, file_mode(*mode)),
            Some(None) => update.remove(path),
            None => continue,
        };
    }
    match files.iter().any(Option::is_some) {
        true => Ok(update.create_updated(repo, tree)?),
        false => Ok(tree.id()),
    }
}

/// The changes made in `tree`, where their files are `ours`; the path of
/// the first one that does not fit. `merged` remembers the files merged
/// for other commits.
fn files_after<'a>(
    repo: &Repository,
    tree: &Tree,
    changes: &'a [Change],
    ours: &[Entry],
    merged: &mut HashMap<(usize, Oid), Option<Oid>>,
) -> Result<std::result::Result<Vec<Option<Entry>>, &'a Path>> {
    let mut files = Vec::with_capacity(changes.len());
    for (index, (change, &ours)) in changes.iter().zip(ours).enumerate() {
        if ours == change.new {
            files.push(None);
            continue;
        }
        let result = match (change.old, ours, change.new) {
            // A folder where the file goes, or a file where its folder does.
            (_, Some((mode, _)), _) if mode == i32::from(FileMode::Tree) => return Ok(Err(&change.path)),
            (_, None, _) if below_a_file(tree, &change.path)? => return Ok(Err(&change.path)),
            (old, ours, new) if ours == old => new,
            (Some(old), Some(ours), Some(new)) => {
                let blob = match () {
                    () if ours.1 == old.1 => Some(new.1),
                    () if new.1 == old.1 || ours.1 == new.1 => Some(ours.1),
                    () => match merged.get(&(index, ours.1)) {
                        Some(blob) => *blob,
                        None => {
                            let blob = merge_file(repo, old, ours, new)?;
                            merged.insert((index, ours.1), blob);
                            blob
                        }
                    },
                };
                let mode = if ours.0 == old.0 { new.0 } else { ours.0 };
                match blob {
                    Some(blob) if ours.0 == old.0 || new.0 == old.0 || ours.0 == new.0 => Some((mode, blob)),
                    _ => return Ok(Err(&change.path)),
                }
            }
            _ => return Ok(Err(&change.path)),
        };
        files.push(Some(result));
    }
    Ok(Ok(files))
}

/// A part of the path above the file is itself a file in `tree`.
fn below_a_file(tree: &Tree, path: &Path) -> Result<bool> {
    for folder in path.ancestors().skip(1).filter(|folder| !folder.as_os_str().is_empty()) {
        if let Some((mode, _)) = entry(tree, folder)? {
            return Ok(mode != i32::from(FileMode::Tree));
        }
    }
    Ok(false)
}

/// The three-way merge of the lines of a file; `None` is a conflict.
fn merge_file(repo: &Repository, old: (i32, Oid), ours: (i32, Oid), new: (i32, Oid)) -> Result<Option<Oid>> {
    for (mode, id) in [old, ours, new] {
        // Links and submodules have no lines, nor have binary files.
        let text = [FileMode::Blob, FileMode::BlobExecutable].map(i32::from).contains(&mode);
        if !text || repo.find_blob(id)?.is_binary() {
            return Ok(None);
        }
    }
    // Trees of this one file: git2 has no merge of three blobs.
    let side = |(mode, id): (i32, Oid)| -> Result<Tree> {
        let mut tree = repo.treebuilder(None)?;
        tree.insert("file", id, mode)?;
        Ok(repo.find_tree(tree.write()?)?)
    };
    let mut index = repo.merge_trees(&side(old)?, &side(ours)?, &side(new)?, None)?;
    match index.has_conflicts() {
        true => Ok(None),
        false => Ok(Some(entry(&repo.find_tree(index.write_tree_to(repo)?)?, Path::new("file"))?.map_or(new.1, |(_, id)| id))),
    }
}

fn file_mode(mode: i32) -> FileMode {
    [FileMode::BlobExecutable, FileMode::Link, FileMode::Commit]
        .into_iter()
        .find(|known| i32::from(*known) == mode)
        .unwrap_or(FileMode::Blob)
}

/// A path as git writes it.
fn git_path(path: &Path) -> Vec<u8> {
    #[cfg(unix)]
    return std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str()).to_vec();
    #[cfg(not(unix))]
    path.to_string_lossy().replace('\\', "/").into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::refs::testing::{repo, run};
    use crate::git::staging::cli;

    fn out(dir: &Path, args: &[&str]) -> String {
        cli(dir, args).unwrap().trim().to_string()
    }

    fn write(dir: &Path, file: &str, text: &str) {
        let file = dir.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    /// Forty lines, some of them replaced.
    fn lines(changed: &[(usize, &str)]) -> String {
        let line = |n: usize| changed.iter().rfind(|(at, _)| *at == n).map_or(n.to_string(), |(_, text)| text.to_string());
        (1..=40).map(|n| line(n) + "\n").collect()
    }

    fn commit(dir: &Path, message: &str) {
        run(dir, &["add", "-A"]);
        run(dir, &["commit", "-qm", message]);
    }

    /// "zero", then "five", "twenty" and "thirty", each a change of the
    /// line of that number in `f` (and a file of its own).
    fn history(name: &str) -> PathBuf {
        let dir = repo(name);
        let mut changed = Vec::new();
        for (message, line) in [("zero", 0), ("five", 5), ("twenty", 20), ("thirty", 30)] {
            changed.push((line, message));
            write(&dir, "f", &lines(&changed));
            write(&dir, &format!("dir/{message}"), message);
            write(&dir, "old/gone", "old");
            commit(&dir, message);
        }
        dir
    }

    const THREE: [(usize, &str); 3] = [(5, "five"), (20, "twenty"), (30, "thirty")];

    fn head(dir: &Path) -> String {
        out(dir, &["rev-parse", "HEAD"])
    }

    fn put(dir: &Path, target: &str) -> Result<PutInto> {
        put_staged_into(dir, target, &head(dir))
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Every kind of change, put into a commit in the middle and into the
    /// root: the trees of the whole history are those of an autosquash
    /// rebase, people, dates and messages stay, and so does what is not
    /// staged.
    #[test]
    fn the_commits_are_those_of_an_autosquash_rebase() {
        for (name, target) in [("put-middle", "HEAD~2"), ("put-root", "HEAD~4")] {
            let dir = history(name);
            if target == "HEAD~4" {
                // The root has no such file: the change has new files only.
                write(&dir, "new/deep/file", "new");
            } else {
                write(&dir, "f", &lines(&[THREE.as_slice(), &[(5, "FIVE"), (12, "twelve")]].concat()));
                write(&dir, "new/deep/file", "new");
                std::fs::remove_dir_all(dir.join("old")).unwrap();
                std::fs::write(dir.join("pic"), [0u8, 1, 2]).unwrap();
                #[cfg(unix)]
                std::os::unix::fs::symlink("f", dir.join("link")).unwrap();
            }
            run(&dir, &["add", "-A"]);
            let before = head(&dir);
            let log = |rev: &str| out(&dir, &["log", "--format=%s|%an|%ae|%ad|%cd", rev]);
            let trees = || out(&dir, &["log", "--format=%T"]);
            let history = log("HEAD");
            // Not staged, in a file that is staged too, and untracked.
            let staged = out(&dir, &["write-tree"]);
            let text = std::fs::read_to_string(dir.join("f")).unwrap() + "not staged\n";
            write(&dir, "f", &text);
            write(&dir, "untracked", "u");
            let status = || out(&dir, &["status", "--porcelain"]);

            let target = out(&dir, &["rev-parse", target]);
            let fit = staged_fits(&dir, &target).unwrap();
            assert_eq!(fit.files, out(&dir, &["diff", "--cached", "--name-only", "--no-renames"]).lines().count());
            assert_eq!(head(&dir), before, "a question moves nothing");
            let done = put(&dir, &target).unwrap();
            assert_eq!(done.head, head(&dir));
            assert_eq!(done.commit, out(&dir, &["rev-parse", &format!("HEAD~{}", fit.above)]));
            assert_eq!(status(), "M f\n?? untracked");
            assert_eq!(std::fs::read_to_string(dir.join("f")).unwrap(), text);
            assert_eq!(log("HEAD"), history);
            run(&dir, &["fsck", "--strict"]);
            let ours = trees();

            // The same by git.
            run(&dir, &["clean", "-fdq"]);
            run(&dir, &["reset", "-q", "--hard", &before]);
            run(&dir, &["read-tree", "-u", "--reset", &staged]);
            run(&dir, &["commit", "-q", "--fixup", &target]);
            run(&dir, &["-c", "sequence.editor=true", "rebase", "-q", "-i", "--autosquash", "--root"]);
            assert_eq!(ours, trees(), "{name}");
            cleanup(&dir);
        }
    }

    /// It does not fit: the commit in the way is named and nothing moves.
    #[test]
    fn a_change_that_does_not_fit_names_the_commit_in_the_way() {
        let dir = history("put-conflict");
        let before = head(&dir);
        let refused = |file: &str, text: Option<&str>, target: &str| {
            match text {
                Some(text) => write(&dir, file, text),
                None => std::fs::remove_file(dir.join(file)).unwrap(),
            }
            run(&dir, &["add", "-A"]);
            let index = out(&dir, &["write-tree"]);
            let error = put(&dir, target).unwrap_err().to_string();
            assert_eq!((head(&dir), out(&dir, &["write-tree"])), (before.clone(), index));
            assert_eq!(staged_fits(&dir, target).unwrap_err().to_string(), error);
            run(&dir, &["reset", "-q", "--hard"]);
            error
        };
        let short = |rev: &str| out(&dir, &["rev-parse", rev])[..7].to_string();
        let (five, twenty, thirty) = (short("HEAD~2"), short("HEAD~1"), short("HEAD"));
        let line = lines(&[THREE.as_slice(), &[(20, "TWENTY")]].concat());
        assert_eq!(
            refused("f", Some(&line), "HEAD~2"),
            format!("Does not fit into {five}: {twenty} \"twenty\" changed f after it. Nothing done.")
        );
        // A file that came later, changed; one line put back as it was.
        assert!(refused("dir/thirty", Some("x"), "HEAD~2").contains(&format!("{thirty} \"thirty\" changed dir/thirty")));
        let back = lines(&THREE[..2]);
        assert!(refused("f", Some(&back), "HEAD~1").contains(&format!("{thirty} \"thirty\" changed f")));
        cleanup(&dir);
    }

    /// Merges above stay merges; a side branch from below the commit
    /// keeps its hashes, one from above it gets the change too.
    #[test]
    fn merges_above_the_commit_are_kept() {
        let dir = history("put-merge");
        run(&dir, &["checkout", "-qb", "below", "HEAD~3"]);
        write(&dir, "below", "b");
        commit(&dir, "below");
        run(&dir, &["checkout", "-qb", "above", "main~1"]);
        write(&dir, "above", "a");
        commit(&dir, "above");
        run(&dir, &["checkout", "-q", "main"]);
        run(&dir, &["merge", "-q", "--no-edit", "below"]);
        run(&dir, &["merge", "-q", "--no-edit", "above"]);
        let graph = || out(&dir, &["log", "--format=%s", "--topo-order"]);
        let (shape, below) = (graph(), out(&dir, &["rev-parse", "below"]));
        write(&dir, "f", &lines(&[THREE.as_slice(), &[(5, "FIVE")]].concat()));
        run(&dir, &["add", "f"]);
        let index = out(&dir, &["write-tree"]);
        let target = out(&dir, &["log", "--format=%H", "--grep=^five"]);
        assert_eq!(staged_fits(&dir, &target).unwrap(), StagedFit { files: 1, above: 5 });
        let done = put(&dir, &target).unwrap();
        assert_eq!((graph(), out(&dir, &["rev-parse", "HEAD^{tree}"])), (shape, index));
        assert_eq!(out(&dir, &["rev-parse", "HEAD~1^2"]), below);
        for rev in [done.commit.as_str(), "HEAD^2", "HEAD~1"] {
            assert!(out(&dir, &["show", &format!("{rev}:f")]).contains("FIVE"), "{rev}");
        }
        assert_eq!(out(&dir, &["diff", "--stat", "HEAD^2~1", "HEAD^2"]).lines().count(), 2, "above changes its own file only");
        // In the way is who wrote the line, not the merge that brought a
        // side branch without it.
        run(&dir, &["checkout", "-qb", "late", "HEAD~3"]);
        write(&dir, "late", "l");
        commit(&dir, "late");
        run(&dir, &["checkout", "-q", "main"]);
        run(&dir, &["merge", "-q", "--no-edit", "late"]);
        write(&dir, "f", &lines(&[THREE.as_slice(), &[(5, "FIVE"), (30, "THIRTY")]].concat()));
        run(&dir, &["add", "f"]);
        let target = out(&dir, &["log", "--format=%H", "--grep=^five"]);
        let error = staged_fits(&dir, &target).unwrap_err().to_string();
        assert!(error.contains("\"thirty\" changed f after it"), "{error}");
        run(&dir, &["reset", "-q", "--hard"]);
        // A merge takes no change.
        write(&dir, "f", "x");
        run(&dir, &["add", "f"]);
        assert!(matches!(put(&dir, "HEAD"), Err(Error::PutIntoMerge(_))));
        cleanup(&dir);
    }

    #[test]
    fn modes_submodules_and_what_is_refused() {
        let dir = history("put-odd");
        assert!(matches!(put(&dir, "HEAD~1"), Err(Error::NothingStaged)));
        // A submodule at a commit that is not in this repository.
        let link = format!("160000,{},sub", "1".repeat(40));
        run(&dir, &["update-index", "--add", "--cacheinfo", &link]);
        run(&dir, &["update-index", "--chmod=+x", "f"]);
        let other = out(&dir, &["commit-tree", "-m", "other", "HEAD^{tree}"]);
        assert!(matches!(put(&dir, &other), Err(Error::NotInBranchHistory(_))));
        assert!(matches!(put_staged_into(&dir, "HEAD~1", &other), Err(Error::HeadMoved)));
        // On a detached HEAD, into the commit "five".
        run(&dir, &["checkout", "-q", "--detach"]);
        let main = out(&dir, &["rev-parse", "main"]);
        let done = put(&dir, "HEAD~2").unwrap();
        let tree = out(&dir, &["ls-tree", &done.commit]);
        assert!(tree.contains("160000 commit") && tree.lines().any(|line| line.starts_with("100755") && line.ends_with("\tf")), "{tree}");
        assert!(out(&dir, &["show", &format!("{}:f", done.commit)]).contains("\n20\n"), "the lines of that commit");
        assert_eq!((out(&dir, &["rev-parse", "main"]), out(&dir, &["diff", "--cached", "--name-only"])), (main, String::new()));
        cleanup(&dir);
    }
}

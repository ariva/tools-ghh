//! Submodules: making one of a git repository that already sits in the
//! working tree, and taking that back while it is not committed.
//!
//! A submodule is three things: a gitlink in the index, a section in
//! `.gitmodules` and a section in `.git/config`. `.gitmodules` is always
//! changed by section, in the file and in the index apart, so lines of
//! the user's own stay where they are, staged or not.

use super::refs::{git, operation_in_progress};
use crate::git::error::{Error, Result};
use std::path::{Path, PathBuf};

const GITMODULES: &str = ".gitmodules";

/// What is known about a repository inside the working tree before it is
/// made a submodule.
#[derive(Debug, Clone, PartialEq)]
pub struct NestedRepo {
    /// From the root of the outer repository, no closing `/`.
    pub path: String,
    /// Short hash and subject of the commit it is on: what the submodule
    /// will point at. `None`: no commit yet.
    pub head: Option<(String, String)>,
    /// Name and URL of each of its remotes, `origin` first.
    pub remotes: Vec<(String, String)>,
    /// A remote branch holds the commit it is on: who clones can get it.
    pub head_on_remote: bool,
    /// It has changes that are not committed inside it.
    pub dirty: bool,
}

/// Root of the working tree: status paths are counted from it.
fn root_of(repo_path: &Path) -> Result<PathBuf> {
    let repo = git2::Repository::discover(repo_path)?;
    Ok(repo.workdir().ok_or(Error::NoWorkdir)?.to_path_buf())
}

/// Root of the working tree of the repository `repo_path` is in; `None`
/// when it has none (a bare repository).
pub fn worktree_root(repo_path: &Path) -> Option<PathBuf> {
    root_of(repo_path).ok()
}

/// `path` with its links resolved, as `canonicalize` gives it, without
/// the `\\?\` Windows puts before it. git, a `/` typed after it and the
/// reader do not know that form. A network path (`\\?\UNC\…`) keeps it.
// ponytail: by the prefix only. A path over 260 letters needs the long
// form on an old Windows; the `dunce` crate when that is met.
pub fn real_path(path: &Path) -> std::io::Result<PathBuf> {
    let real = path.canonicalize()?;
    #[cfg(windows)]
    if let Some(plain) = real.to_str().and_then(|text| text.strip_prefix(r"\\?\")).filter(|rest| !rest.starts_with("UNC")) {
        return Ok(PathBuf::from(plain));
    }
    Ok(real)
}

/// The folder a repository is listed under: the root of its working
/// tree, or its git directory when it is bare, with links resolved.
/// `path` may be any folder inside it. An error when it is in none.
pub fn repo_root(path: &Path) -> Result<PathBuf> {
    let repo = git2::Repository::discover(path)?;
    Ok(real_path(repo.workdir().unwrap_or_else(|| repo.path()))?)
}

/// What the list of repositories shows of the one at `root`: what is
/// checked out (the branch, the short hash of a detached HEAD) and the
/// URL of `origin`. `None`: no repository there. Read by libgit2, so a
/// long list does not start a `git` process per row.
pub fn repo_glance(root: &Path) -> Option<(String, Option<String>)> {
    let repo = git2::Repository::open(root).ok()?;
    let head = match repo.head() {
        Ok(head) if head.is_branch() => head.shorthand().unwrap_or("?").to_string(),
        Ok(head) => head.target().map_or("detached".into(), |id| id.to_string()[..7].to_string()),
        // A branch without a commit yet.
        Err(_) => "no commits".into(),
    };
    let origin = repo.find_remote("origin").ok().and_then(|remote| remote.url().map(String::from));
    Some((head, origin))
}

/// A path git prints (`rev-parse --git-dir`), made absolute.
fn git_path(root: &Path, flag: &str) -> Result<PathBuf> {
    Ok(root.join(git(root, &["rev-parse", flag])?.trim()))
}

/// Read the nested repository at `path` (as the status list has it, with
/// or without the closing `/`). Nothing in it is changed.
pub fn nested_repo(repo_path: &Path, path: &str) -> Result<NestedRepo> {
    let path = path.trim_end_matches('/').to_string();
    let inner = root_of(repo_path)?.join(&path);
    let head = git(&inner, &["log", "-1", "--format=%h%x1f%s"]).ok().and_then(|out| {
        let (hash, subject) = out.trim_end().split_once('\u{1f}')?;
        Some((hash.to_string(), subject.to_string()))
    });
    let mut remotes: Vec<(String, String)> = git(&inner, &["remote"])
        .unwrap_or_default()
        .lines()
        .filter_map(|name| {
            // The URL as written, not as `insteadOf` of this machine
            // would rewrite it: it goes into a file others read.
            let url = git(&inner, &["config", "--get", &format!("remote.{name}.url")]).ok()?;
            Some((name.to_string(), url.trim().to_string()))
        })
        .filter(|(_, url)| !url.is_empty())
        .collect();
    // Stable: the others keep git's order behind `origin`.
    remotes.sort_by_key(|(name, _)| name != "origin");
    let head_on_remote = head.is_some()
        && git(&inner, &["branch", "-r", "--contains", "HEAD"]).is_ok_and(|out| !out.trim().is_empty());
    // `core.fsmonitor` names a program git would start: not from the
    // config of a repository that was only found lying here.
    let dirty = git(&inner, &["-c", "core.fsmonitor=false", "status", "--porcelain"])
        .is_ok_and(|out| !out.trim().is_empty());
    Ok(NestedRepo {
        path,
        head,
        remotes,
        head_on_remote,
        dirty,
    })
}

/// A folder whose `.git` is a file: its git data is kept somewhere else.
/// A worktree of another repository (`git worktree add`) is that, and a
/// repository made with `--separate-git-dir`. Such a folder is not made
/// a submodule: a submodule is a repository of its own, and this one's
/// commits, branches and index belong to the place the file names.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkedGitDir {
    /// Where the `.git` file points; `None`: it names no folder.
    pub git_dir: Option<PathBuf>,
    /// The repository the folder is a worktree of: its working tree, or
    /// its git folder when it is bare. `None`: not a worktree.
    pub worktree_of: Option<PathBuf>,
}

/// What the `.git` file of the folder `path` (from `root`) says; `None`
/// when `.git` is a folder or missing. Only files are read, no git is
/// run.
pub fn linked_git_dir(root: &Path, path: &str) -> Option<LinkedGitDir> {
    let folder = root.join(path.trim_end_matches('/'));
    let dot_git = folder.join(".git");
    if !dot_git.is_file() {
        return None;
    }
    // `gitdir: <path>`, counted from the folder when it is relative.
    let absolute = |from: &Path, to: &str| {
        let to = from.join(to.trim());
        real_path(&to).unwrap_or(to)
    };
    let git_dir = std::fs::read_to_string(&dot_git)
        .ok()
        .and_then(|text| text.lines().find_map(|line| line.strip_prefix("gitdir:").map(str::to_string)))
        .map(|to| absolute(&folder, &to));
    // The git folder of a worktree has a file `commondir`: the way to
    // the git folder of the repository it belongs to.
    let worktree_of = git_dir.as_ref().and_then(|git_dir| {
        let common = absolute(git_dir, &std::fs::read_to_string(git_dir.join("commondir")).ok()?);
        match common.file_name().is_some_and(|name| name == ".git") {
            true => common.parent().map(Path::to_path_buf),
            false => Some(common),
        }
    });
    Some(LinkedGitDir { git_dir, worktree_of })
}

impl LinkedGitDir {
    /// One line for the status line: why `Space` did not add `path`.
    /// Short; where the git data is and what to do is in the diff pane.
    pub fn refusal(&self, path: &str) -> String {
        let path = path.trim_end_matches('/');
        let how = match (&self.worktree_of, &self.git_dir) {
            (Some(_), _) => "worktree of another repository",
            (None, Some(_)) => "kept outside the folder",
            (None, None) => "its .git names no git folder",
        };
        format!("{path}/ cannot be added as a submodule: its git is external ({how}).")
    }

    /// What the diff pane says about the folder: what it is, why it is
    /// not made a submodule, what can be done instead.
    pub fn note(&self, path: &str) -> String {
        let folder = path.trim_end_matches('/');
        let points_to = match &self.git_dir {
            Some(git_dir) => format!("    {}", git_dir.display()),
            None => "    (nowhere: the file has no `gitdir:` line)".into(),
        };
        let (what, way_out) = match &self.worktree_of {
            Some(repo) => (
                format!("{path} is a worktree of another repository:\n    {}\n", repo.display()),
                format!(
                    "Move the worktree out of this repository:\n\
                     \x20   git -C {} worktree move <this folder> <elsewhere>\n",
                    repo.display()
                ),
            ),
            None => (
                format!("{path} is a git repository that keeps its git data outside the folder.\n"),
                format!(
                    "Make it a repository with its own .git folder (a fresh clone\n\
                     in its place); Space on that makes it a submodule.\n\
                     \x20   git clone <url> {folder}\n"
                ),
            ),
        };
        format!(
            "{what}\
             Its .git is a file that points there:\n\
             {points_to}\n\
             \n\
             It cannot be added as a submodule from here. A submodule is a\n\
             repository of its own; the commits, branches and index of this\n\
             folder belong to the place above. Space says so and adds nothing.\n\
             \n\
             It is not staged as files either; a (stage all) leaves it out.\n\
             \n\
             What can be done:\n\
             Leave it out for good: a line `{path}` in .gitignore.\n\
             {way_out}"
        )
    }
}

/// Why `nested` cannot be made a submodule now, in words for the status
/// line; `None` when nothing is in the way. Asked before the questions
/// and again right before the add.
pub fn submodule_refusal(repo_path: &Path, nested: &NestedRepo) -> Option<String> {
    let path = &nested.path;
    if let Some(operation) = operation_in_progress(repo_path) {
        return Some(format!("A {operation} is in progress: finish or abort it first."));
    }
    let root = root_of(repo_path).ok()?;
    if git_path(&root, "--git-dir").is_ok_and(|dir| dir.join("index.lock").exists()) {
        return Some("Another git command is running here (index.lock). Try again when it is done.".into());
    }
    if let Some(link) = linked_git_dir(&root, path) {
        return Some(link.refusal(path));
    }
    if nested.head.is_none() {
        return Some(format!("{path}/ has no commit yet: commit inside it first."));
    }
    if git(&root, &["ls-files", "--unmerged", "--", GITMODULES]).is_ok_and(|out| !out.trim().is_empty()) {
        return Some(".gitmodules is in conflict: resolve it first.".into());
    }
    let index_copy = git(&root, &["show", &format!(":{GITMODULES}")]).ok();
    let listed = |sections: Vec<(String, String)>| {
        sections.into_iter().find(|(name, at)| name == path || at == path).map(|(name, _)| name)
    };
    let in_file = listed(sections_of(&root, &root.join(GITMODULES)));
    let in_index = index_copy.and_then(|text| with_temp_copy(&root, &text, |copy| Ok(listed(sections_of(&root, copy)))).ok()?);
    if let Some(name) = in_file.or(in_index) {
        return Some(format!(
            ".gitmodules already has a submodule \"{name}\" for {path}: remove that section first."
        ));
    }
    if git(&root, &["config", "--get", &format!("submodule.{path}.url")]).is_ok() {
        return Some(format!(
            ".git/config has a section submodule.{path} left from an older submodule. \
             Remove it: git config --remove-section submodule.{path}"
        ));
    }
    if git_path(&root, "--git-common-dir").is_ok_and(|dir| dir.join("modules").join(path).exists()) {
        return Some(format!(
            ".git/modules/{path} is left from an older submodule of that name: remove that folder first."
        ));
    }
    if git(&root, &["ls-files", "--", &format!("{path}/")]).is_ok_and(|out| !out.trim().is_empty()) {
        return Some(format!("Files under {path}/ are tracked by this repository: not added."));
    }
    None
}

/// Why a typed URL is not taken; `None`: it goes to git as it is.
pub fn submodule_url_problem(url: &str) -> Option<String> {
    if url.trim().is_empty() {
        return Some("Type the URL the submodule is cloned from.".into());
    }
    if url.chars().any(char::is_control) {
        return Some("The URL has a line break or a control character in it.".into());
    }
    None
}

/// A path on this machine, or one counted from the remote of the outer
/// repository: others who clone may not reach it.
pub fn submodule_url_is_local(url: &str) -> bool {
    url.starts_with(['/', '.', '~']) || url.starts_with("file:") || !url.contains([':', '@'])
}

// ── .gitmodules by section ───────────────────────────────────────────────────

/// Name and path of every `[submodule "name"]` section of the file;
/// empty when the file is missing or not a config file.
fn sections_of(root: &Path, file: &Path) -> Vec<(String, String)> {
    let Some(file) = file.to_str() else {
        return Vec::new();
    };
    // -z: `key\nvalue\0`, so a name or a path may hold anything.
    git(root, &["config", "-z", "-f", file, "--get-regexp", r"^submodule\..*\.path$"])
        .unwrap_or_default()
        .split('\0')
        .filter_map(|record| {
            let (key, path) = record.split_once('\n')?;
            let name = key.strip_prefix("submodule.")?.strip_suffix(".path")?;
            Some((name.to_string(), path.to_string()))
        })
        .collect()
}

/// `text` as a file `work` may read and change with `git config -f`;
/// the file is removed afterwards.
fn with_temp_copy<T>(root: &Path, text: &str, work: impl FnOnce(&Path) -> Result<T>) -> Result<T> {
    // In the git folder: on the same disk, and nowhere a status sees it.
    let copy = git_path(root, "--git-dir")?.join(format!("ghh-gitmodules-{}.tmp", std::process::id()));
    std::fs::write(&copy, text)?;
    let done = work(&copy);
    let _ = std::fs::remove_file(&copy);
    done
}

/// Take the section `name` out of the config file; a file without it is
/// left as it is.
fn remove_section(root: &Path, file: &Path, name: &str) {
    if let Some(file) = file.to_str() {
        let _ = git(root, &["config", "-f", file, "--remove-section", &format!("submodule.{name}")]);
    }
}

/// Put `text` into the index as `.gitmodules`; `None` takes the entry out.
fn set_index_gitmodules(root: &Path, text: Option<&str>) -> Result<()> {
    let Some(text) = text else {
        git(root, &["update-index", "--force-remove", "--", GITMODULES])?;
        return Ok(());
    };
    let blob = with_temp_copy(root, text, |copy| {
        let copy = copy.to_str().ok_or_else(|| Error::Cli("path of the git folder is not UTF-8".into()))?;
        git(root, &["hash-object", "-w", "--", copy])
    })?;
    let entry = format!("100644,{},{GITMODULES}", blob.trim());
    git(root, &["update-index", "--add", "--cacheinfo", &entry])?;
    Ok(())
}

/// `.gitmodules` as it is in the file and in the index; `None` = not there.
struct Gitmodules {
    file: Option<String>,
    index: Option<String>,
}

fn read_gitmodules(root: &Path) -> Gitmodules {
    Gitmodules {
        file: std::fs::read_to_string(root.join(GITMODULES)).ok(),
        index: git(root, &["show", &format!(":{GITMODULES}")]).ok(),
    }
}

/// The file on disk as `text` has it; `None` removes it.
fn write_gitmodules_file(root: &Path, text: Option<&str>) -> Result<()> {
    let file = root.join(GITMODULES);
    match text {
        Some(text) => std::fs::write(file, text)?,
        None if file.exists() => std::fs::remove_file(file)?,
        None => {}
    }
    Ok(())
}

// ── Adding, taking back ──────────────────────────────────────────────────────

/// Make the nested repository at `path` a submodule cloned from `url`
/// (`git submodule add` on a folder that is a repository already: nothing
/// is cloned, the URL is not contacted, the folder is not touched).
/// Staged afterwards: the gitlink and the one new section of
/// `.gitmodules`; lines of the user's own in that file stay as they were.
/// When git fails, everything is put back as it was.
pub fn add_nested_as_submodule(repo_path: &Path, path: &str, url: &str) -> Result<()> {
    let nested = nested_repo(repo_path, path)?;
    if let Some(why) = submodule_refusal(repo_path, &nested).or_else(|| submodule_url_problem(url)) {
        return Err(Error::Cli(why));
    }
    let path = nested.path.as_str();
    let root = root_of(repo_path)?;
    let before = read_gitmodules(&root);
    // `--`: a URL that starts with `-` is no option.
    if let Err(refused) = git(&root, &["submodule", "--quiet", "add", "--", url, path]) {
        // git may have written a part before it stopped.
        let _ = git(&root, &["update-index", "--force-remove", "--", path]);
        let _ = write_gitmodules_file(&root, before.file.as_deref());
        let _ = set_index_gitmodules(&root, before.index.as_deref());
        let _ = git(&root, &["config", "--remove-section", &format!("submodule.{path}")]);
        return Err(refused);
    }
    // git staged the whole file. Where the file and the index differed
    // before (lines not staged, a file never added), the index gets what
    // it had plus the new section, nothing else.
    if before.file != before.index {
        let file = root.join(GITMODULES);
        let name = section_at(&root, &file, path);
        let key = |field: &str| format!("submodule.{name}.{field}");
        let file = file.to_str().ok_or_else(|| Error::Cli("path of the repository is not UTF-8".into()))?;
        let written_url = git(&root, &["config", "-f", file, "--get", &key("url")])?;
        let staged = with_temp_copy(&root, before.index.as_deref().unwrap_or(""), |copy| {
            let copy_path = copy.to_str().ok_or_else(|| Error::Cli("path of the git folder is not UTF-8".into()))?;
            git(&root, &["config", "-f", copy_path, &key("path"), path])?;
            git(&root, &["config", "-f", copy_path, &key("url"), written_url.trim()])?;
            Ok(std::fs::read_to_string(copy)?)
        })?;
        set_index_gitmodules(&root, Some(&staged))?;
    }
    Ok(())
}

/// Name of the section of `file` whose path is `path`; the path itself
/// when there is none (the name `git submodule add` gives).
fn section_at(root: &Path, file: &Path, path: &str) -> String {
    sections_of(root, file)
        .into_iter()
        .find(|(_, at)| at == path)
        .map_or_else(|| path.to_string(), |(name, _)| name)
}

/// The gitlinks in the index that the last commit does not have:
/// submodules added and not committed yet. One `git diff` of the index.
pub fn added_submodules(repo_path: &Path) -> Vec<String> {
    // `:000000 160000 <hash> <hash> A\0path\0`
    let raw = git(repo_path, &["diff", "--cached", "--raw", "-z", "--no-renames", "--diff-filter=A"])
        .unwrap_or_default();
    let mut fields = raw.split('\0');
    let mut added = Vec::new();
    while let (Some(meta), Some(path)) = (fields.next(), fields.next()) {
        if meta.split(' ').nth(1) == Some("160000") {
            added.push(path.to_string());
        }
    }
    added
}

/// `path` is one of [`added_submodules`].
pub fn is_added_submodule(repo_path: &Path, path: &str) -> bool {
    added_submodules(repo_path).iter().any(|added| added == path)
}

/// Take back a submodule that was added and is not committed: the
/// gitlink leaves the index, its section leaves `.gitmodules` (file and
/// index apart, every other line kept) and `.git/config`. A `.gitmodules`
/// that is empty afterwards and that the last commit does not have is
/// removed. The folder itself is not touched: it is a nested repository
/// again. What happened is read from git, so it works the same for a
/// submodule added on the command line.
pub fn take_back_submodule(repo_path: &Path, path: &str) -> Result<()> {
    let path = path.trim_end_matches('/');
    if !is_added_submodule(repo_path, path) {
        return Err(Error::Cli(format!(
            "{path} is not a submodule that was added and not committed yet. Nothing done."
        )));
    }
    let root = root_of(repo_path)?;
    let file = root.join(GITMODULES);
    let now = read_gitmodules(&root);
    let in_head = git(&root, &["cat-file", "-e", &format!("HEAD:{GITMODULES}")]).is_ok();
    // The name is read where the section is: the file, else the index.
    let mut name = section_at(&root, &file, path);
    let blank = |text: &str| text.trim().is_empty();

    let staged = match &now.index {
        Some(text) => Some(with_temp_copy(&root, text, |copy| {
            if name == path {
                name = section_at(&root, copy, path);
            }
            remove_section(&root, copy, &name);
            Ok(std::fs::read_to_string(copy)?)
        })?),
        None => None,
    };
    git(&root, &["update-index", "--force-remove", "--", path])?;
    match staged {
        Some(text) if blank(&text) && !in_head => set_index_gitmodules(&root, None)?,
        Some(text) if Some(&text) != now.index.as_ref() => set_index_gitmodules(&root, Some(&text))?,
        _ => {}
    }
    if now.file.is_some() {
        remove_section(&root, &file, &name);
        if !in_head && std::fs::read_to_string(&file).is_ok_and(|text| blank(&text)) {
            write_gitmodules_file(&root, None)?;
        }
    }
    // Missing when the submodule was never initialised here: fine.
    let _ = git(&root, &["config", "--remove-section", &format!("submodule.{name}")]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::refs::testing::{repo, run};

    /// A repository is listed under its root from any folder inside it,
    /// a bare one under its git directory; the glance names the branch
    /// and origin, a detached HEAD by its hash, and nothing for a folder
    /// that is no repository.
    #[test]
    fn a_repository_is_found_and_glanced_at_from_its_root() {
        let dir = repo("glance");
        let root = real_path(&dir).unwrap();
        // A network share keeps its long form (see `real_path`).
        let text = root.to_string_lossy();
        assert!(!text.starts_with(r"\\?\") || text.starts_with(r"\\?\UNC\"), "{text}");
        std::fs::create_dir_all(dir.join("deep/er")).unwrap();
        assert_eq!(repo_root(&dir.join("deep/er")).unwrap(), root);
        let origin = dir.parent().unwrap().join("origin.git");
        assert_eq!(repo_root(&origin).unwrap(), real_path(&origin).unwrap());
        assert!(repo_root(dir.parent().unwrap()).is_err());

        let (head, url) = repo_glance(&root).unwrap();
        assert_eq!((head.as_str(), url.as_deref()), ("main", origin.to_str()));
        run(&dir, &["checkout", "-q", "--detach"]);
        let (head, _) = repo_glance(&root).unwrap();
        assert!(head.len() == 7 && head.chars().all(|c| c.is_ascii_hexdigit()), "{head}");
        assert!(repo_glance(&origin).is_some(), "a bare repository");
        assert!(repo_glance(dir.parent().unwrap()).is_none());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    const URL: &str = "https://example.invalid/team/inner.git";

    /// A repository at `dir/<path>` with one commit and, when given, a
    /// remote `origin`.
    fn nest(dir: &Path, path: &str, origin: Option<&str>) -> PathBuf {
        let inner = dir.join(path);
        std::fs::create_dir_all(&inner).unwrap();
        run(&inner, &["init", "-q"]);
        std::fs::write(inner.join("x.txt"), "x\n").unwrap();
        run(&inner, &["add", "x.txt"]);
        run(
            &inner,
            &["-c", "user.name=T", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "commit", "-qm", "inner one"],
        );
        if let Some(url) = origin {
            run(&inner, &["remote", "add", "origin", url]);
        }
        inner
    }

    /// Everything a submodule touches, to compare before and after.
    fn state(dir: &Path) -> (String, Option<String>, String, String) {
        (
            git(dir, &["status", "--porcelain=v2", "--untracked-files=all"]).unwrap(),
            std::fs::read_to_string(dir.join(GITMODULES)).ok(),
            git(dir, &["show", &format!(":{GITMODULES}")]).unwrap_or_else(|_| "<not in the index>".into()),
            std::fs::read_to_string(dir.join(".git/config")).unwrap(),
        )
    }

    fn done(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn a_nested_repository_is_read_without_changing_it() {
        let dir = repo("sub-facts");
        let inner = nest(&dir, "libs/inner", None);
        run(&inner, &["remote", "add", "backup", "/srv/backup.git"]);
        run(&inner, &["remote", "add", "origin", URL]);
        let nested = nested_repo(&dir, "libs/inner/").unwrap();
        assert_eq!(nested.path, "libs/inner");
        assert_eq!(nested.head.as_ref().unwrap().1, "inner one");
        assert_eq!(
            nested.remotes,
            [("origin".to_string(), URL.to_string()), ("backup".to_string(), "/srv/backup.git".to_string())]
        );
        assert!(!nested.head_on_remote, "never pushed");
        assert!(!nested.dirty);
        std::fs::write(inner.join("y.txt"), "y\n").unwrap();
        assert!(nested_repo(&dir, "libs/inner").unwrap().dirty);
        assert_eq!(submodule_refusal(&dir, &nested), None);
        done(&dir);
    }

    #[test]
    fn urls_are_checked_and_local_ones_are_told_apart() {
        assert!(submodule_url_problem("  ").is_some());
        assert!(submodule_url_problem("https://a/b\nc").is_some());
        assert_eq!(submodule_url_problem("-u https://a/b.git"), None, "git gets it behind --");
        for local in ["/srv/x.git", "../x.git", "./x", "~/x", "file:///srv/x", "x"] {
            assert!(submodule_url_is_local(local), "{local}");
        }
        for remote in [URL, "git@github.com:team/x.git", "ssh://git@host/x.git"] {
            assert!(!submodule_url_is_local(remote), "{remote}");
        }
    }

    /// Add, then take back: status, `.gitmodules` (file and index) and
    /// `.git/config` are byte for byte what they were, and the folder
    /// has not been touched.
    #[test]
    fn add_then_take_back_leaves_nothing_behind() {
        let dir = repo("sub-round-trip");
        let inner = nest(&dir, "libs/my inner", Some(URL));
        let before = state(&dir);

        add_nested_as_submodule(&dir, "libs/my inner/", URL).unwrap();
        assert!(is_added_submodule(&dir, "libs/my inner"));
        let index = git(&dir, &["ls-files", "--stage"]).unwrap();
        assert!(index.contains("160000 ") && index.contains(GITMODULES), "{index}");
        let written = std::fs::read_to_string(dir.join(GITMODULES)).unwrap();
        assert!(written.contains("path = libs/my inner") && written.contains(URL), "{written}");
        assert!(std::fs::read_to_string(dir.join(".git/config")).unwrap().contains("[submodule \"libs/my inner\"]"));

        take_back_submodule(&dir, "libs/my inner").unwrap();
        assert_eq!(state(&dir), before);
        assert!(!dir.join(GITMODULES).exists());
        assert!(inner.join("x.txt").exists() && inner.join(".git").is_dir());
        assert!(take_back_submodule(&dir, "libs/my inner").is_err(), "nothing to take back twice");
        done(&dir);
    }

    /// `.gitmodules` with a committed submodule, a staged line and a line
    /// not staged: the add stages its one section, the take back removes
    /// it, and the user's lines stay on the side they were on.
    #[test]
    fn lines_of_the_user_in_gitmodules_stay_where_they_were() {
        let dir = repo("sub-own-lines");
        nest(&dir, "inner", Some(URL));
        let committed = "[submodule \"old\"]\n\tpath = old\n\turl = https://example.invalid/old.git\n";
        std::fs::write(dir.join(GITMODULES), committed).unwrap();
        run(&dir, &["add", GITMODULES]);
        run(&dir, &["commit", "-qm", "gitmodules"]);
        let staged = format!("{committed}# staged note\n");
        std::fs::write(dir.join(GITMODULES), &staged).unwrap();
        run(&dir, &["add", GITMODULES]);
        let in_file = format!("{staged}# note that is not staged\n");
        std::fs::write(dir.join(GITMODULES), &in_file).unwrap();
        let before = state(&dir);

        add_nested_as_submodule(&dir, "inner", URL).unwrap();
        let (_, file, index, _) = state(&dir);
        let file = file.unwrap();
        assert!(file.starts_with(&in_file) && file.contains("[submodule \"inner\"]"), "{file}");
        assert!(index.starts_with(&staged) && index.contains("[submodule \"inner\"]"), "{index}");
        assert!(!index.contains("not staged"), "the user's line was staged along:\n{index}");

        take_back_submodule(&dir, "inner").unwrap();
        assert_eq!(state(&dir), before);
        done(&dir);
    }

    /// Two added, one taken back, then the other: each time only its own
    /// section goes.
    #[test]
    fn two_submodules_are_taken_back_one_by_one() {
        let dir = repo("sub-two");
        nest(&dir, "one", Some(URL));
        nest(&dir, "two", None);
        let before = state(&dir);
        add_nested_as_submodule(&dir, "one", URL).unwrap();
        let with_one = state(&dir);
        add_nested_as_submodule(&dir, "two", "git@example.invalid:team/two.git").unwrap();
        assert!(state(&dir).2.contains("[submodule \"two\"]"));

        take_back_submodule(&dir, "two").unwrap();
        assert_eq!(state(&dir), with_one);
        take_back_submodule(&dir, "one").unwrap();
        assert_eq!(state(&dir), before);
        done(&dir);
    }

    /// Added by `git` on the command line, with a name that is not the
    /// path: taken back all the same, read from what git wrote.
    #[test]
    fn a_submodule_added_outside_ghh_is_taken_back_too() {
        let dir = repo("sub-outside");
        nest(&dir, "inner", None);
        let before = state(&dir);
        run(&dir, &["submodule", "--quiet", "add", "--name", "its name", URL, "inner"]);
        assert!(is_added_submodule(&dir, "inner"));
        take_back_submodule(&dir, "inner").unwrap();
        assert_eq!(state(&dir), before);

        // Only `git add inner`: a gitlink and nothing else.
        run(&dir, &["-c", "advice.addEmbeddedRepo=false", "add", "inner"]);
        take_back_submodule(&dir, "inner").unwrap();
        assert_eq!(state(&dir), before);
        done(&dir);
    }

    /// Once committed it is a submodule of the repository, not an add to
    /// take back.
    #[test]
    fn a_committed_submodule_is_not_taken_back() {
        let dir = repo("sub-committed");
        nest(&dir, "inner", None);
        add_nested_as_submodule(&dir, "inner", URL).unwrap();
        run(&dir, &["commit", "-qm", "submodule"]);
        assert!(!is_added_submodule(&dir, "inner"));
        let before = state(&dir);
        assert!(take_back_submodule(&dir, "inner").is_err());
        assert_eq!(state(&dir), before);
        done(&dir);
    }

    #[test]
    fn what_is_in_the_way_is_named_and_nothing_is_changed() {
        let dir = repo("sub-refusals");
        let refusal = |path: &str| {
            let before = state(&dir);
            let why = submodule_refusal(&dir, &nested_repo(&dir, path).unwrap());
            let refused = add_nested_as_submodule(&dir, path, URL);
            assert_eq!(refused.is_err(), why.is_some(), "{path}: {why:?}");
            if why.is_some() {
                assert_eq!(state(&dir), before, "{path}");
            }
            why.unwrap_or_default()
        };

        // No commit inside.
        std::fs::create_dir(dir.join("empty")).unwrap();
        run(&dir.join("empty"), &["init", "-q"]);
        assert_eq!(refusal("empty"), "empty/ has no commit yet: commit inside it first.");

        // A section, a config entry, a folder left from an older one.
        nest(&dir, "inner", None);
        std::fs::write(dir.join(GITMODULES), "[submodule \"x\"]\n\tpath = inner\n\turl = u\n").unwrap();
        assert!(refusal("inner").starts_with(".gitmodules already has a submodule \"x\" for inner"));
        std::fs::remove_file(dir.join(GITMODULES)).unwrap();
        run(&dir, &["config", "submodule.inner.url", "u"]);
        assert!(refusal("inner").starts_with(".git/config has a section submodule.inner"));
        run(&dir, &["config", "--remove-section", "submodule.inner"]);
        std::fs::create_dir_all(dir.join(".git/modules/inner")).unwrap();
        assert!(refusal("inner").starts_with(".git/modules/inner is left"));
        std::fs::remove_dir_all(dir.join(".git/modules")).unwrap();

        // Another git command holds the index.
        std::fs::write(dir.join(".git/index.lock"), "").unwrap();
        assert!(refusal("inner").starts_with("Another git command is running"));
        std::fs::remove_file(dir.join(".git/index.lock")).unwrap();

        // A `.git` file: the git data is kept somewhere else.
        let linked = dir.join("linked");
        std::fs::create_dir(&linked).unwrap();
        std::fs::write(linked.join(".git"), "gitdir: ../inner/.git\n").unwrap();
        assert_eq!(
            refusal("linked"),
            "linked/ cannot be added as a submodule: its git is external (kept outside the folder)."
        );
        std::fs::write(linked.join(".git"), "nothing\n").unwrap();
        assert_eq!(
            refusal("linked"),
            "linked/ cannot be added as a submodule: its git is external (its .git names no git folder)."
        );
        std::fs::remove_dir_all(&linked).unwrap();

        // A URL git cannot take is refused before anything is written.
        let before = state(&dir);
        assert!(add_nested_as_submodule(&dir, "inner", " ").is_err());
        assert_eq!(state(&dir), before);

        assert_eq!(refusal("inner"), "", "nothing in the way any more");
        done(&dir);
    }

    /// A worktree of another repository inside the working tree: its
    /// `.git` is a file pointing into that repository. It is listed as a
    /// nested repository, `Space` is refused with the name of the other
    /// repository, and the diff pane says why and what to do.
    #[test]
    fn a_worktree_of_another_repository_is_refused_with_the_reason() {
        let dir = repo("sub-worktree");
        let other = repo("sub-worktree-other");
        run(&other, &["worktree", "add", "-q", dir.join("wt").to_str().unwrap(), "-b", "side"]);
        let (root, other) = (real_path(&dir).unwrap(), real_path(&other).unwrap());

        let link = linked_git_dir(&root, "wt/").expect("a .git file");
        assert_eq!(link.worktree_of.as_deref(), Some(other.as_path()));
        assert_eq!(link.git_dir, Some(other.join(".git/worktrees/wt")));
        assert_eq!(linked_git_dir(&root, "nothing-here"), None);

        let before = state(&dir);
        let why = submodule_refusal(&dir, &nested_repo(&dir, "wt/").unwrap()).unwrap();
        assert_eq!(
            why,
            "wt/ cannot be added as a submodule: its git is external (worktree of another repository)."
        );
        assert!(add_nested_as_submodule(&dir, "wt", URL).is_err());
        assert_eq!(state(&dir), before);

        // The diff pane: no offer of Space, the other repository named.
        let entry = crate::git::FileStatus {
            path: "wt/".into(),
            stage_state: crate::git::StageState::NestedRepo,
            status_char: 'R',
        };
        let note = crate::git::get_file_diff(&dir, &entry).unwrap();
        assert!(note.starts_with(&format!("wt/ is a worktree of another repository:\n    {}\n", other.display())), "{note}");
        assert!(note.contains("cannot be added as a submodule") && note.contains("worktree move"), "{note}");
        assert!(!note.contains("Space makes it a submodule"), "{note}");

        // A repository with a `.git` folder still gets the offer.
        nest(&dir, "inner", None);
        let entry = crate::git::FileStatus { path: "inner/".into(), ..entry };
        assert!(crate::git::get_file_diff(&dir, &entry).unwrap().contains("Space makes it a submodule"));
        done(&dir);
        done(&other);
    }

    /// git refuses the add (the folder is ignored here): the state is
    /// what it was, the user's own `.gitmodules` included.
    #[test]
    fn a_failed_add_is_rolled_back() {
        let dir = repo("sub-rollback");
        nest(&dir, "inner", None);
        std::fs::write(dir.join(".git/info/exclude"), "inner\n").unwrap();
        std::fs::write(dir.join(GITMODULES), "# mine, never added\n").unwrap();
        let before = state(&dir);
        let refused = add_nested_as_submodule(&dir, "inner", URL).unwrap_err();
        assert!(refused.to_string().contains("ignored"), "{refused}");
        assert_eq!(state(&dir), before);
        done(&dir);
    }

    /// A `.gitmodules` the user wrote and never added: only the section
    /// is staged, the file keeps the user's lines; the take back leaves
    /// it untracked as it was.
    #[test]
    fn an_untracked_gitmodules_keeps_its_lines_out_of_the_index() {
        let dir = repo("sub-untracked-file");
        nest(&dir, "inner", None);
        std::fs::write(dir.join(GITMODULES), "# mine, never added\n").unwrap();
        let before = state(&dir);
        add_nested_as_submodule(&dir, "inner", URL).unwrap();
        let (_, file, index, _) = state(&dir);
        assert!(file.unwrap().starts_with("# mine, never added\n"));
        assert!(!index.contains("mine") && index.contains("[submodule \"inner\"]"), "{index}");
        take_back_submodule(&dir, "inner").unwrap();
        assert_eq!(state(&dir), before);
        done(&dir);
    }
}

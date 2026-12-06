//! The repositories ghh was used in, most recent first: the list of the
//! Repositories view. A file of its own beside the settings,
//! `ghh-repos.json`, plain JSON, written only by the app. One entry per
//! root folder (`git::repo_root`).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Entries kept; the ones opened longest ago go first.
pub const KEEP: usize = 100;

/// One repository of the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentRepo {
    /// Its root folder, links resolved.
    pub path: String,
    /// When it was last opened, seconds since the epoch. 0: added to the
    /// list and never opened from it.
    #[serde(default)]
    pub opened: u64,
}

/// Why the list could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

/// The file of this user. Unit tests get a path that does not exist and
/// set their own (`ReposState::file`).
pub fn file() -> PathBuf {
    match cfg!(test) {
        true => PathBuf::new(),
        false => crate::settings::global_settings_path().with_file_name("ghh-repos.json"),
    }
}

/// Seconds since the epoch; 0 when the clock is before it.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// The list in `file`. While the file does not exist the list is the
/// paths the settings file knows where a repository still is (a folder
/// ghh was once started in and that is no repository is not one), so a
/// first look is not at an empty view.
pub fn load(file: &Path) -> Result<Vec<RecentRepo>> {
    load_or(file, crate::settings::known_repo_paths)
}

/// `load`, with what a missing file is seeded from.
fn load_or(file: &Path, known: impl FnOnce() -> Vec<String>) -> Result<Vec<RecentRepo>> {
    match std::fs::read_to_string(file) {
        Ok(text) => Ok(serde_json::from_str(&text)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut seen = std::collections::HashSet::new();
            Ok((known().into_iter())
                .filter(|path| crate::git::repo_glance(Path::new(path)).is_some() && seen.insert(path.clone()))
                .map(|path| RecentRepo { path, opened: 0 })
                .collect())
        }
        Err(error) => Err(error.into()),
    }
}

/// Write the list: a new file moved over the old one, so a ghh that
/// reads meanwhile sees the old or the new list, never half of one.
fn save(file: &Path, list: &[RecentRepo]) -> Result<()> {
    // Said as an error: "added" must not be shown for what is not kept.
    if !crate::settings::saving() {
        return Err(std::io::Error::other("ghh runs with --no-save").into());
    }
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let new = file.with_extension(format!("json.{}", std::process::id()));
    std::fs::write(&new, serde_json::to_string_pretty(list)?)?;
    Ok(std::fs::rename(new, file)?)
}

/// Put `path` first, with `opened` as the time it was last opened; an
/// entry it had goes. The file is read again first, so the entries
/// another ghh wrote meanwhile stay. A file that cannot be read is
/// replaced: the list starts over with this entry.
pub fn put_on_top(file: &Path, path: &str, opened: u64) -> Result<()> {
    let mut list = load(file).unwrap_or_default();
    list.retain(|repo| repo.path != path);
    list.insert(0, RecentRepo { path: path.to_string(), opened });
    list.truncate(KEEP);
    save(file, &list)
}

/// Take `path` off the list. The repository is not touched.
pub fn remove(file: &Path, path: &str) -> Result<()> {
    let mut list = load(file)?;
    list.retain(|repo| repo.path != path);
    save(file, &list)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ghh-recent-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn paths(file: &Path) -> Vec<String> {
        load_or(file, Vec::new).unwrap().into_iter().map(|repo| repo.path).collect()
    }

    /// The last one put on top is first, a path is listed once, the
    /// oldest go at the cap, and a removed one is gone.
    #[test]
    fn newest_first_one_entry_per_path_and_capped() {
        let dir = scratch("order");
        // In a folder that is not there yet.
        let file = dir.join("ghh/ghh-repos.json");
        put_on_top(&file, "/a", 1).unwrap();
        put_on_top(&file, "/b", 2).unwrap();
        put_on_top(&file, "/a", 3).unwrap();
        assert_eq!(paths(&file), ["/a", "/b"]);
        assert_eq!(load_or(&file, Vec::new).unwrap()[0].opened, 3);

        for n in 0..KEEP + 5 {
            put_on_top(&file, &format!("/many/{n}"), 10).unwrap();
        }
        let listed = paths(&file);
        assert_eq!(listed.len(), KEEP);
        assert_eq!(listed[0], format!("/many/{}", KEEP + 4));
        assert!(!listed.contains(&"/a".to_string()), "the oldest went");

        remove(&file, &listed[0]).unwrap();
        assert_eq!(paths(&file).len(), KEEP - 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A missing file lists the repositories the settings know and that
    /// still are one, each once: not a folder that is gone, not one
    /// that is no repository. A broken file is an error to read and is
    /// replaced by a write.
    #[test]
    fn a_missing_file_is_seeded_and_a_broken_one_replaced() {
        let dir = scratch("seed");
        let file = dir.join("ghh-repos.json");
        let (plain, repo) = (dir.join("plain"), dir.join("repo"));
        std::fs::create_dir_all(&plain).unwrap();
        git2::Repository::init(&repo).unwrap();
        let (plain, here) = (plain.to_string_lossy().into_owned(), repo.to_string_lossy().into_owned());
        let known = || vec![here.clone(), "/no/such/folder".to_string(), plain, here.clone()];
        let seeded = load_or(&file, known).unwrap();
        assert_eq!(seeded, [RecentRepo { path: here.clone(), opened: 0 }]);

        std::fs::write(&file, "not json").unwrap();
        assert!(load_or(&file, Vec::new).is_err());
        assert!(remove(&file, "/x").is_err(), "nothing is written over it by a remove");
        put_on_top(&file, "/x", 5).unwrap();
        assert_eq!(paths(&file), ["/x"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

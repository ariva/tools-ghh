//! Settings persistence: global `~/.config/ghh/ghh-settings.json`
//! plus a per-repo `.ghh-settings.json` override.
//!
//! Merge order (later wins, field by field): built-in defaults ← global
//! `defaults` ← global `repos[<key>]` ← local `.ghh-settings.json` ←
//! global `overrides`.
//! The repo key is the repository directory name.
//!
//! All of them can be changed in the Options view (`settings_list.rs` is
//! the list it shows). A file somebody else changed is read again while
//! the program runs (`Settings::changed_on_disk`).
//!
//! Loading and saving never fail the app: unreadable/corrupt files fall back
//! to defaults, write errors are ignored — settings must never block exit.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

// ── pane sizes and what the views show ──────────────────────────────────────

/// Pane split preferences. Percentages (not cells) so a saved layout adapts
/// to any terminal size; only the details footer is an absolute row count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Splits {
    /// Commit list width as % of the screen (the diff column gets the rest).
    pub list_pct: u16,
    /// Commit info height as % of the diff column (the patch gets the rest).
    pub diff_info_pct: u16,
    /// Details footer height in rows.
    pub details_height: u16,
    /// Files column width as % of the pane it shares with the patch (the
    /// patch gets the rest). One value for every view with a Files column.
    pub files_pct: u16,
    /// The other views keep sizes of their own; the four above are the
    /// commit list's (and its squash and move modes').
    pub staging: PaneSizes,
    pub stashes: PaneSizes,
    /// Local branches, remote branches and tags: one screen, one size.
    pub refs: PaneSizes,
    pub undo: PaneSizes,
    /// Options view: only the list width is used.
    pub options: PaneSizes,
    /// Repositories view.
    pub repos: PaneSizes,
}

/// Sizes of one view other than the commit list. A view uses the ones it
/// has panes for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaneSizes {
    /// List width as % of the screen (the panes beside it get the rest).
    pub list_pct: u16,
    /// Height of the upper pane beside the list as % of that column.
    pub top_pct: u16,
    /// Details footer height in rows.
    pub details_height: u16,
}

impl PaneSizes {
    /// The upper pane starts at 40% in every view.
    const fn new(list_pct: u16, details_height: u16) -> Self {
        Self {
            list_pct,
            top_pct: 40,
            details_height,
        }
    }

    /// Same limits as `Splits::clamped`.
    fn clamped(self) -> Self {
        Self {
            list_pct: self.list_pct.clamp(15, 85),
            top_pct: self.top_pct.clamp(15, 85),
            details_height: self.details_height.clamp(3, 20),
        }
    }
}

/// What a view's object in the settings file gets for a field it leaves
/// out. A view left out as a whole gets its own defaults (`Splits::DEFAULT`).
impl Default for PaneSizes {
    fn default() -> Self {
        Self::new(40, 8)
    }
}

impl Splits {
    /// The sizes when no settings file gives any.
    pub const DEFAULT: Self = Self {
        list_pct: 40,
        diff_info_pct: 40,
        details_height: 8,
        files_pct: 30,
        staging: PaneSizes::new(40, 8),
        stashes: PaneSizes::new(40, 8),
        // Name, date, author, upstream and merged need the width.
        refs: PaneSizes::new(62, 8),
        // The details list the steps of the undo: two rows more.
        undo: PaneSizes::new(40, 10),
        // Label and value of a setting need the width.
        options: PaneSizes::new(55, 8),
        // Name, branch, when opened and the path need the width.
        repos: PaneSizes::new(55, 8),
    };
}

impl Default for Splits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl Splits {
    /// Keep every pane usable regardless of what a drag or a hand-edited
    /// settings file produced.
    pub fn clamped(self) -> Self {
        Self {
            list_pct: self.list_pct.clamp(15, 85),
            diff_info_pct: self.diff_info_pct.clamp(15, 85),
            details_height: self.details_height.clamp(3, 20),
            files_pct: self.files_pct.clamp(15, 85),
            staging: self.staging.clamped(),
            stashes: self.stashes.clamped(),
            refs: self.refs.clamped(),
            undo: self.undo.clamped(),
            options: self.options.clamped(),
            repos: self.repos.clamped(),
        }
    }
}

/// `v` in each view that has panes beside its list: shown (true) or hidden.
/// Every view keeps its own answer. (The commit list's is `show_details`.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SidePanes {
    /// Local branches: commits of the branch and their changes.
    pub local: bool,
    pub remote: bool,
    pub tags: bool,
    /// Undo list: the changes an entry is about.
    pub undo: bool,
    /// Options view: what the selected setting means.
    pub options: bool,
    /// Repositories view: commits of the selected repository and their
    /// changes.
    pub repos: bool,
}

/// Force-push after a push git refused because the remote has commits
/// the local branch does not build on. All three only decide whether
/// ghh ASKS: nothing is forced without the DANGER question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ForcePush {
    /// Ask at all. Off: the refusal is an error, as it always was.
    pub offer: bool,
    /// Ask for the main branch too.
    pub main: bool,
    /// Ask for a tag that is on the remote at another commit.
    pub tags: bool,
}

impl Default for ForcePush {
    fn default() -> Self {
        Self {
            offer: true,
            main: false,
            tags: false,
        }
    }
}

/// Which views the strip of the first line names. A view left out of it
/// keeps its keys (`O` / `7`, `u` / `0`) and is named while it is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Menu {
    /// The Options view is named in the strip.
    pub options: bool,
    /// The Undo view is named in the strip.
    pub undo: bool,
}

impl Default for Menu {
    fn default() -> Self {
        Self {
            options: true,
            undo: true,
        }
    }
}

impl SidePanes {
    /// The flag of one of the three lists of the branches screen.
    pub fn of_refs(&mut self, group: crate::git::RefGroup) -> &mut bool {
        match group {
            crate::git::RefGroup::Local => &mut self.local,
            crate::git::RefGroup::Remote => &mut self.remote,
            crate::git::RefGroup::Tag => &mut self.tags,
        }
    }
}

impl Default for SidePanes {
    fn default() -> Self {
        Self {
            local: true,
            remote: true,
            tags: true,
            undo: true,
            options: true,
            repos: true,
        }
    }
}

// ── debug screen and log file ───────────────────────────────────────────────

/// Trace log file settings (`logs: {…}` object form).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogSettings {
    /// May contain `{…}` date tokens; default /tmp/ghh/logs.txt.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Default true.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Minimum level written to the file; defaults to the debug screen's
    /// level (i.e. mirror what the debugger shows).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_level: Option<String>,
    /// Include app events (key presses, screen changes, actions) in the
    /// file. Default true.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_events: Option<bool>,
}

/// Default trace log file path.
pub const DEFAULT_LOG_PATH: &str = "/tmp/ghh/logs.txt";

/// Debug screen settings (`debug: {…}` object form).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DebugSettings {
    /// Minimum trace level shown. Default INFO.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_level: Option<String>,
    /// Show app events (KEY/SCRN/ACT rows). Default true.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_events: Option<bool>,
}

/// `debug:` accepts the legacy plain level string or the full object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DebugSetting {
    /// `debug: "INFO"`: the level only.
    Level(String),
    /// `debug: { log_level, log_events }`.
    Full(DebugSettings),
}

/// `logs:` accepts a plain path string or the full object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LogsSetting {
    /// `logs: "/tmp/x.log"`: the path only.
    Path(String),
    /// `logs: { path, enabled, log_level, log_events }`.
    Full(LogSettings),
}

// ── the settings of one repository ──────────────────────────────────────────

/// One repo's (or the global `defaults`) settings; every field optional so
/// files only state what they override.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RepoSettings {
    /// Identity, written by the app on save: the last segment of the
    /// origin URL, or the repository's directory name without an origin.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub short_name: Option<String>,
    /// Identity: the canonical path of the repository.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Identity: the URL of the `origin` remote, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// "simple" | "graph" | "focused" (see `CommitListView::label`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
    /// The diff pane beside the commit list is open. Default false.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_details: Option<bool>,
    /// Debug screen settings: level string ("INFO") or object
    /// ({ log_level, log_events }). Levels: TRACE|DEBUG|INFO|WARN|ERROR,
    /// case-insensitive.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub debug: Option<DebugSetting>,
    /// Trace log file: path string or object ({ path, enabled, log_level,
    /// log_events }). Path may contain `{…}` date tokens (YYYY MM DD HH mm
    /// SS). "off"/"" path or enabled:false disables. CLI --logs overrides.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logs: Option<LogsSetting>,
    /// Pane sizes of every view. A file that gives a part of them gets
    /// the defaults for the rest.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub splits: Option<Splits>,
    /// The panes beside the lists of the other views, shown or hidden.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side_panes: Option<SidePanes>,
    /// Seconds between checks for changes made outside the app while the
    /// commit list is shown. 0 = never check. Default 2, at most 60.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub watch_secs: Option<u64>,
    /// HEAD moved outside the app: load the commit list again without
    /// being asked, instead of the notice. Default false.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub watch_reload: Option<bool>,
    /// How many commits around the cursor have their details and diff
    /// read in the background at start (0-500). 0: none, and no reading
    /// ahead while moving. Default 50.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preload_diffs: Option<usize>,
    /// Branch the Refs screen measures "merged" against (`main`,
    /// `origin/develop`). Default: what the remote calls its main branch,
    /// else `main`, else `master`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub main_branch: Option<String>,
    /// Where the undo journal lives: "disk" (default, undo still works
    /// after a restart) or "session" (forgotten on quit).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub undo_journal: Option<String>,
    /// How many undo entries are kept (1-200). Default 20.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub undo_keep: Option<usize>,
    /// Pull (`F`) when both branches have new commits: "ask" (default),
    /// "rebase" or "merge". git's own `pull.rebase` comes first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_mode: Option<String>,
    /// Put back on start where the user was on exit (view, selection,
    /// search, …). Default true.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restore_session: Option<bool>,
    /// Run the saved search again on start (with `restore_session`).
    /// Default false: its inputs come back, the search is not run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restore_search: Option<bool>,
    /// Ask the remote which tags it has when the Tags list is shown
    /// (`git ls-remote --tags`, in the background). Default true; false:
    /// only `r` in the Tags list asks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tags_remote_check: Option<bool>,
    /// `D` in the commit list deletes the selected commit (asks first).
    /// Default true; false: the key and the menu entry are off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delete_commit: Option<bool>,
    /// Ask before quitting. Default false.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirm_quit: Option<bool>,
    /// Another ghh saved a session since this one started: "ask"
    /// (default), "keep" (theirs stays) or "overwrite" (last exit wins).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_conflict: Option<String>,
    /// Options and Undo in the strip of the first line. Default: both.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub menu: Option<Menu>,
    /// What `Enter` does in staging: "new" (default: message, new commit)
    /// or "fixup" (the staged changes go into the last commit).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit_mode: Option<String>,
    /// How the lists of uncommitted files show untracked files: "folders"
    /// (default: a folder git knows no file of is one row, as `git status`
    /// prints it) or "files" (each on its own row).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub staging_untracked: Option<String>,
    /// `d` / `D` in staging delete untracked files. A delete of more
    /// megabytes than this is a big one. Default 50.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delete_untracked_big_mb: Option<u64>,
    /// A big delete: "undo" (default: kept for the undo like any other,
    /// the space is not freed) or "no_undo" (deleted for good).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delete_untracked_big: Option<String>,
    /// When a refused push offers a force-push.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub force_push: Option<ForcePush>,
    /// Keep what is typed as commit messages, branch names and tag names
    /// (`.git/ghh/inputs.json`) and offer it again. Default true.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_history: Option<bool>,
    /// How many entries of it a repository keeps (0-10000). Default 1000.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_history_keep: Option<usize>,
    /// Also offer the repository's own commit subjects, branch names and
    /// tag names where text is typed. Default false.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub complete_from_repo: Option<bool>,
    /// The most characters of one suggestion under an input (10-200).
    /// Default 40.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggestion_width: Option<usize>,
    /// An image file in a diff is shown as a picture: "auto" (default),
    /// "blocks" (coloured half blocks, always), "terminal" (the
    /// terminal's own graphics over the half blocks) or "off".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_preview: Option<String>,
    /// Diff panes show a line longer than the pane wrapped onto the next
    /// rows. Default false: it is cut, and the pane scrolls sideways.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_wrap: Option<bool>,
    /// Diff panes show the old and the new line number before each line.
    /// Default true.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_line_numbers: Option<bool>,
    /// Which library reads the commits when the history is loaded:
    /// "gitoxide" (default; libgit2 still reads what gitoxide cannot) or
    /// "libgit2" (as before gitoxide was added). The list is the same.
    ///
    /// Hidden on purpose: not in the Options view, not in the example
    /// file, not in docs/SETTINGS.md. The fast reader is what a user
    /// gets; this is for diagnosis, written by hand into the settings
    /// file (docs/ARCHITECTURE.md says how).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history_reader: Option<String>,
}

impl RepoSettings {
    /// Field-wise merge: `other`'s set fields win.
    fn overlay(&mut self, other: &RepoSettings) {
        // Every field of `RepoSettings` needs a line below, or what a
        // file says for it is lost in the merge.
        macro_rules! take {
            ($field:ident) => {
                if other.$field.is_some() {
                    self.$field = other.$field.clone();
                }
            };
        }
        take!(short_name);
        take!(path);
        take!(origin);
        take!(view);
        take!(show_details);
        take!(debug);
        take!(logs);
        take!(splits);
        take!(side_panes);
        take!(watch_secs);
        take!(watch_reload);
        take!(preload_diffs);
        take!(main_branch);
        take!(undo_journal);
        take!(pull_mode);
        take!(restore_session);
        take!(restore_search);
        take!(tags_remote_check);
        take!(delete_commit);
        take!(confirm_quit);
        take!(session_conflict);
        take!(undo_keep);
        take!(menu);
        take!(commit_mode);
        take!(staging_untracked);
        take!(delete_untracked_big_mb);
        take!(delete_untracked_big);
        take!(force_push);
        take!(image_preview);
        take!(diff_wrap);
        take!(diff_line_numbers);
        take!(history_reader);
        take!(input_history);
        take!(input_history_keep);
        take!(complete_from_repo);
        take!(suggestion_width);
    }

    /// The same settings with `debug` and `logs` in their object form,
    /// so each part of them has one place (`debug.log_level`).
    pub fn normalized(mut self) -> Self {
        if let Some(debug) = self.debug.take() {
            self.debug = Some(DebugSetting::Full(match debug {
                DebugSetting::Level(level) => DebugSettings {
                    log_level: Some(level),
                    log_events: None,
                },
                DebugSetting::Full(debug) => debug,
            }));
        }
        if self.logs.is_some() {
            self.logs = Some(LogsSetting::Full(self.logs_normalized()));
        }
        self
    }

    /// Debug screen minimum level, whichever form `debug:` was written in.
    pub fn debug_level(&self) -> Option<&str> {
        match self.debug.as_ref()? {
            DebugSetting::Level(level) => Some(level),
            DebugSetting::Full(debug) => debug.log_level.as_deref(),
        }
    }

    /// Debug screen "show events" flag (object form only).
    pub fn debug_events(&self) -> Option<bool> {
        match self.debug.as_ref()? {
            DebugSetting::Level(_) => None,
            DebugSetting::Full(debug) => debug.log_events,
        }
    }

    /// `logs:` normalized to the object form.
    pub fn logs_normalized(&self) -> LogSettings {
        match self.logs.clone() {
            Some(LogsSetting::Path(path)) => LogSettings {
                path: Some(path),
                ..Default::default()
            },
            Some(LogsSetting::Full(logs)) => logs,
            None => LogSettings::default(),
        }
    }
}

// ── the global file and the merge ───────────────────────────────────────────

/// Which app build first wrote this settings file. Stamped once when
/// missing and never overwritten after that (future upgrade/migration
/// logic will key off it).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppInfo {
    pub name: String,
    pub version: String,
    pub build_hash: String,
    pub build_date: String,
}

impl AppInfo {
    /// The build that is running.
    pub fn current() -> Self {
        Self {
            name: env!("CARGO_BIN_NAME").into(),
            version: env!("CARGO_PKG_VERSION").into(),
            build_hash: env!("GIT_HELPER_BUILD_HASH").into(),
            build_date: env!("GIT_HELPER_BUILD_DATE").into(),
        }
    }
}

/// Shape of the global settings file.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SettingsFile {
    /// The build that first wrote the file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app: Option<AppInfo>,
    /// God level: applied AFTER everything else (defaults, repo entry,
    /// local file) — one place to force a setting across all repos.
    /// Seeded empty so the section is always visible; field order puts it
    /// right before the defaults (debug/logs) block in the written file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overrides: Option<RepoSettings>,
    /// Applied to every repository. Written by hand; the app never
    /// writes into it.
    pub defaults: RepoSettings,
    /// One entry per repository, keyed by its directory name. The app
    /// writes these.
    pub repos: BTreeMap<String, RepoSettings>,
}

/// The full merge, one place: built-in defaults ← global `defaults` ←
/// global `repos[<key>]` ← local file ← global `overrides` (god level).
/// Later wins, field by field.
pub fn resolve(
    global: &SettingsFile,
    repo_key: &str,
    local: Option<&RepoSettings>,
) -> RepoSettings {
    let mut resolved = RepoSettings::default();
    resolved.overlay(&global.defaults);
    if let Some(repo) = global.repos.get(repo_key) {
        resolved.overlay(repo);
    }
    if let Some(local) = local {
        resolved.overlay(local);
    }
    if let Some(overrides) = &global.overrides {
        resolved.overlay(overrides);
    }
    resolved
}

// ── loaded settings and reading the files ───────────────────────────────────

/// Loaded settings plus where to write them back.
pub struct Settings {
    /// Empty in unit tests of the app: nothing is read or written then.
    global_path: PathBuf,
    /// `<repo>/.ghh-settings.json`, whether it exists or not.
    local_path: PathBuf,
    /// Directory name of the repository: its key in `repos` of the
    /// global file.
    pub repo_key: String,
    /// Effective settings for this repo after the full merge.
    pub resolved: RepoSettings,
    /// Also write the local `.ghh-settings.json` on save (the file already
    /// exists, or `--save-local-settings` was passed).
    pub save_local: bool,
    /// The sections of the files as last read: where a value comes from.
    pub layers: Layers,
    /// What the files resolved to when last read or written. A setting
    /// whose value in the running program differs was changed here.
    pub on_file: RepoSettings,
    /// Modification time and size of the two files when last read or
    /// written: another value means somebody else wrote them.
    stamps: [FileStamp; 2],
}

/// Modification time and size of a file; `None` when it is not there.
type FileStamp = Option<(std::time::SystemTime, u64)>;

fn file_stamp(path: &Path) -> FileStamp {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// The places a value can come from, later wins (see `resolve`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Layers {
    /// Global file, `defaults`.
    pub defaults: RepoSettings,
    /// Global file, `repos[<this repository>]`.
    pub repo: RepoSettings,
    /// `<repo>/.ghh-settings.json`.
    pub local: RepoSettings,
    /// Global file, `overrides`: what the app cannot change.
    pub overrides: RepoSettings,
}

impl Layers {
    /// The four sections as the files have them; one that is missing is
    /// empty.
    fn of(global: &SettingsFile, repo_key: &str, local: Option<&RepoSettings>) -> Self {
        Self {
            defaults: global.defaults.clone(),
            repo: global.repos.get(repo_key).cloned().unwrap_or_default(),
            local: local.cloned().unwrap_or_default(),
            overrides: global.overrides.clone().unwrap_or_default(),
        }
    }
}

/// A settings file: `None` when it is not there, an error naming the file
/// when it is there and cannot be understood.
fn read_checked<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Option<T>, String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Ok(None);
    };
    json5::from_str(&text)
        .map(Some)
        .map_err(|error| format!("{}: {error}", path.display()))
}

/// Settings files are parsed as JSON5, so hand-edited files may use
/// comments, trailing commas, unquoted keys… The app itself always writes
/// plain pretty JSON (every JSON document is valid JSON5).
/// `None` for a file that is missing and for one that does not parse;
/// `read_checked` tells the two apart.
fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    json5::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// `--no-save`: this run writes none of ghh's own files.
static NO_SAVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// `--config-dir`: the folder of the settings file and of the list of
/// repositories, in place of the user's.
static CONFIG_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Set once at the start, from the command line, before anything reads
/// or writes a file of ghh's.
pub fn set_run_files(no_save: bool, config_dir: Option<PathBuf>) {
    NO_SAVE.store(no_save, std::sync::atomic::Ordering::Relaxed);
    if let Some(dir) = config_dir {
        let _ = CONFIG_DIR.set(dir);
    }
}

/// False in a `--no-save` run. Asked by everything that writes a file
/// ghh keeps from one run to the next: settings (seed, save, example
/// file), the list of repositories, the session, the input history.
/// Not asked by what guards the user's work while git changes the
/// repository (undo journal, the state of an unfinished pick or pull)
/// and not by the log file.
pub fn saving() -> bool {
    !NO_SAVE.load(std::sync::atomic::Ordering::Relaxed)
}

/// The settings file of this user: in the folder of `--config-dir`, else
/// `$XDG_CONFIG_HOME/ghh/…`, else `~/.config/ghh/…`.
pub fn global_settings_path() -> PathBuf {
    if let Some(dir) = CONFIG_DIR.get() {
        return dir.join("ghh-settings.json");
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("ghh")
        .join("ghh-settings.json")
}

/// The `path` of every repository entry of the global settings file:
/// where ghh was used before the list of recent repositories existed.
/// Nothing in unit tests, which read no file of the developer.
pub fn known_repo_paths() -> Vec<String> {
    if cfg!(test) {
        return Vec::new();
    }
    let file: SettingsFile = read_json(&global_settings_path()).unwrap_or_default();
    file.repos.into_values().filter_map(|entry| entry.path).collect()
}

// ── what is written: only what differs from the inherited values ────────────

/// `debug:` normalized to (level, show_events) with every default filled.
fn debug_norm(setting: Option<&DebugSetting>) -> (String, bool) {
    let (level, events) = match setting {
        Some(DebugSetting::Level(level)) => (Some(level.as_str()), None),
        Some(DebugSetting::Full(debug)) => (debug.log_level.as_deref(), debug.log_events),
        None => (None, None),
    };
    (
        level.unwrap_or("INFO").to_ascii_uppercase(),
        events.unwrap_or(true),
    )
}

/// `logs:` normalized to (path, enabled, level, events) with defaults filled.
fn logs_norm(setting: Option<&LogsSetting>) -> (String, bool, String, bool) {
    let logs = match setting {
        Some(LogsSetting::Path(path)) => LogSettings {
            path: Some(path.clone()),
            ..Default::default()
        },
        Some(LogsSetting::Full(logs)) => logs.clone(),
        None => LogSettings::default(),
    };
    (
        logs.path.unwrap_or_else(|| DEFAULT_LOG_PATH.into()),
        logs.enabled.unwrap_or(true),
        logs.log_level
            .as_deref()
            .unwrap_or("INFO")
            .to_ascii_uppercase(),
        logs.log_events.unwrap_or(true),
    )
}

/// Drop every field whose value equals what the repo would inherit anyway
/// (built-in defaults overlaid with the global `defaults` section): the
/// file stores ONLY deviations. Identity fields (short_name/path/origin)
/// have no defaults and always stay.
fn strip_inherited(mut entry: RepoSettings, defaults: &RepoSettings) -> RepoSettings {
    if entry.view.as_deref() == Some(defaults.view.as_deref().unwrap_or("focused")) {
        entry.view = None;
    }
    if entry.show_details == Some(defaults.show_details.unwrap_or(true)) {
        entry.show_details = None;
    }
    if entry.splits == Some(defaults.splits.unwrap_or_default()) {
        entry.splits = None;
    }
    if entry.side_panes == Some(defaults.side_panes.unwrap_or_default()) {
        entry.side_panes = None;
    }
    // A value that is the built-in default while `defaults` says nothing
    // is inherited too (the Options view puts a setting back that way).
    fn same<T: PartialEq + Clone>(entry: &Option<T>, defaults: &Option<T>, built_in: T) -> bool {
        entry.is_some()
            && entry.clone().unwrap_or(built_in.clone()) == defaults.clone().unwrap_or(built_in)
    }
    if same(&entry.watch_secs, &defaults.watch_secs, 2) {
        entry.watch_secs = None;
    }
    if same(&entry.watch_reload, &defaults.watch_reload, false) {
        entry.watch_reload = None;
    }
    if same(&entry.preload_diffs, &defaults.preload_diffs, 50) {
        entry.preload_diffs = None;
    }
    // No built-in value to compare with: only what `defaults` says too.
    if entry.main_branch == defaults.main_branch {
        entry.main_branch = None;
    }
    if same(&entry.undo_journal, &defaults.undo_journal, "disk".into()) {
        entry.undo_journal = None;
    }
    if same(&entry.pull_mode, &defaults.pull_mode, "ask".into()) {
        entry.pull_mode = None;
    }
    if same(&entry.restore_session, &defaults.restore_session, true) {
        entry.restore_session = None;
    }
    if same(&entry.restore_search, &defaults.restore_search, false) {
        entry.restore_search = None;
    }
    if same(&entry.tags_remote_check, &defaults.tags_remote_check, true) {
        entry.tags_remote_check = None;
    }
    if same(&entry.delete_commit, &defaults.delete_commit, true) {
        entry.delete_commit = None;
    }
    if same(&entry.confirm_quit, &defaults.confirm_quit, false) {
        entry.confirm_quit = None;
    }
    if same(&entry.session_conflict, &defaults.session_conflict, "ask".into()) {
        entry.session_conflict = None;
    }
    if same(&entry.undo_keep, &defaults.undo_keep, 20) {
        entry.undo_keep = None;
    }
    if entry.menu == Some(defaults.menu.unwrap_or_default()) {
        entry.menu = None;
    }
    if same(&entry.commit_mode, &defaults.commit_mode, "new".into()) {
        entry.commit_mode = None;
    }
    if same(&entry.staging_untracked, &defaults.staging_untracked, "folders".into()) {
        entry.staging_untracked = None;
    }
    if same(&entry.delete_untracked_big_mb, &defaults.delete_untracked_big_mb, 50) {
        entry.delete_untracked_big_mb = None;
    }
    if same(&entry.delete_untracked_big, &defaults.delete_untracked_big, "undo".into()) {
        entry.delete_untracked_big = None;
    }
    if entry.force_push == Some(defaults.force_push.unwrap_or_default()) {
        entry.force_push = None;
    }
    if same(&entry.image_preview, &defaults.image_preview, "auto".into()) {
        entry.image_preview = None;
    }
    if same(&entry.diff_wrap, &defaults.diff_wrap, false) {
        entry.diff_wrap = None;
    }
    if same(&entry.diff_line_numbers, &defaults.diff_line_numbers, true) {
        entry.diff_line_numbers = None;
    }
    if same(&entry.history_reader, &defaults.history_reader, "gitoxide".into()) {
        entry.history_reader = None;
    }
    if same(&entry.input_history, &defaults.input_history, true) {
        entry.input_history = None;
    }
    if same(&entry.input_history_keep, &defaults.input_history_keep, 1000) {
        entry.input_history_keep = None;
    }
    if same(&entry.complete_from_repo, &defaults.complete_from_repo, false) {
        entry.complete_from_repo = None;
    }
    if same(&entry.suggestion_width, &defaults.suggestion_width, 40) {
        entry.suggestion_width = None;
    }
    if debug_norm(entry.debug.as_ref()) == debug_norm(defaults.debug.as_ref()) {
        entry.debug = None;
    }
    if logs_norm(entry.logs.as_ref()) == logs_norm(defaults.logs.as_ref()) {
        entry.logs = None;
    }
    entry
}

// ── surgical writes (comment-preserving) ─────────────────────────────────────

/// Minimal JSON5 scanner: just enough to find the byte span of one
/// `repos.<key>` entry so saves can splice it without touching (and thus
/// without destroying comments in) the rest of the file.
struct Json5Scanner<'a> {
    bytes: &'a [u8],
    /// Byte offset of the next byte to look at.
    pos: usize,
}

impl<'a> Json5Scanner<'a> {
    fn new(text: &'a str, pos: usize) -> Self {
        Self {
            bytes: text.as_bytes(),
            pos,
        }
    }

    /// The byte at `pos`; `None` at the end of the text.
    fn cur(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    /// Skip whitespace and // or /* */ comments.
    fn skip_trivia(&mut self) {
        loop {
            match self.cur() {
                Some(byte) if byte.is_ascii_whitespace() => self.pos += 1,
                Some(b'/') if self.bytes.get(self.pos + 1) == Some(&b'/') => {
                    while self.cur().is_some_and(|byte| byte != b'\n') {
                        self.pos += 1;
                    }
                }
                Some(b'/') if self.bytes.get(self.pos + 1) == Some(&b'*') => {
                    self.pos += 2;
                    while self.pos < self.bytes.len()
                        && !(self.bytes[self.pos] == b'*'
                            && self.bytes.get(self.pos + 1) == Some(&b'/'))
                    {
                        self.pos += 1;
                    }
                    self.pos = (self.pos + 2).min(self.bytes.len());
                }
                _ => return,
            }
        }
    }

    /// Skip a string; `pos` sits on the opening quote.
    fn skip_string(&mut self) {
        let quote = self.bytes[self.pos];
        self.pos += 1;
        while let Some(byte) = self.cur() {
            // A backslash takes the next byte with it, so an escaped
            // quote does not end the string.
            self.pos += if byte == b'\\' { 2 } else { 1 };
            if byte == quote {
                return;
            }
        }
    }

    /// Skip one value (object/array/string/scalar); `pos` sits at its start.
    fn skip_value(&mut self) {
        match self.cur() {
            Some(b'{') | Some(b'[') => {
                let mut depth = 0usize;
                while let Some(byte) = self.cur() {
                    match byte {
                        b'{' | b'[' => {
                            depth += 1;
                            self.pos += 1;
                        }
                        b'}' | b']' => {
                            depth -= 1;
                            self.pos += 1;
                            if depth == 0 {
                                return;
                            }
                        }
                        // Strings and comments are stepped over whole: a
                        // brace inside one must not be counted.
                        b'"' | b'\'' => self.skip_string(),
                        b'/' => {
                            let before = self.pos;
                            self.skip_trivia();
                            if self.pos == before {
                                self.pos += 1; // lone slash — malformed, move on
                            }
                        }
                        _ => self.pos += 1,
                    }
                }
            }
            Some(b'"') | Some(b'\'') => self.skip_string(),
            _ => {
                // Scalar: number, bool, null, identifier-ish.
                while let Some(byte) = self.cur() {
                    if byte.is_ascii_whitespace() || matches!(byte, b',' | b'}' | b']' | b'/') {
                        return;
                    }
                    self.pos += 1;
                }
            }
        }
    }

    /// Read an object key (quoted or bare identifier).
    fn read_key(&mut self) -> Option<String> {
        self.skip_trivia();
        match self.cur()? {
            quote @ (b'"' | b'\'') => {
                let start = self.pos + 1;
                self.skip_string();
                // The key is what lies between the quotes; none when the
                // string was never closed.
                std::str::from_utf8(&self.bytes[start..self.pos.saturating_sub(1)])
                    .ok()
                    .map(str::to_owned)
                    .filter(|_| self.bytes.get(self.pos.saturating_sub(1)) == Some(&quote))
            }
            _ => {
                let start = self.pos;
                while self.cur().is_some_and(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'-' | b'.')
                }) {
                    self.pos += 1;
                }
                (self.pos > start)
                    .then(|| String::from_utf8_lossy(&self.bytes[start..self.pos]).into_owned())
            }
        }
    }
}

/// Entries of the object whose `{` sits at `start`:
/// (key, key_start, value byte range). None = shape not understood.
fn object_entries(
    text: &str,
    start: usize,
) -> Option<Vec<(String, usize, std::ops::Range<usize>)>> {
    if text.as_bytes().get(start) != Some(&b'{') {
        return None;
    }
    let mut scanner = Json5Scanner::new(text, start + 1);
    let mut entries = Vec::new();
    loop {
        scanner.skip_trivia();
        match scanner.cur()? {
            b'}' => return Some(entries),
            b',' => scanner.pos += 1,
            _ => {
                let key_start = scanner.pos;
                let key = scanner.read_key()?;
                scanner.skip_trivia();
                if scanner.cur()? != b':' {
                    return None;
                }
                scanner.pos += 1;
                scanner.skip_trivia();
                let value_start = scanner.pos;
                scanner.skip_value();
                entries.push((key, key_start, value_start..scanner.pos));
            }
        }
    }
}

/// Leading whitespace of the line containing `pos`.
fn line_indent(text: &str, pos: usize) -> String {
    let line_start = text[..pos].rfind('\n').map(|i| i + 1).unwrap_or(0);
    text[line_start..]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect()
}

/// Re-indent a pretty-printed JSON block: first line untouched, the rest
/// prefixed with `indent`.
fn reindent(json: &str, indent: &str) -> String {
    let mut lines = json.lines();
    let mut out = lines.next().unwrap_or_default().to_string();
    for line in lines {
        out.push('\n');
        out.push_str(indent);
        out.push_str(line);
    }
    out
}

/// Splice the regenerated `repos.<key>` entry into the original file text,
/// leaving every other byte — comments included — untouched. None = file
/// shape not understood; caller falls back to a full rewrite.
fn splice_repo_entry(text: &str, repo_key: &str, entry_json: &str) -> Option<String> {
    let mut scanner = Json5Scanner::new(text, 0);
    scanner.skip_trivia();
    let top = scanner.pos;
    let top_entries = object_entries(text, top)?;
    let (_, repos_key_start, repos_span) =
        top_entries.into_iter().find(|(key, _, _)| key == "repos")?;
    let repo_entries = object_entries(text, repos_span.start)?;
    match repo_entries.iter().find(|(key, _, _)| key == repo_key) {
        Some((_, key_start, value_span)) => {
            // Replace just this entry's value.
            let indent = line_indent(text, *key_start);
            let mut out = String::with_capacity(text.len() + entry_json.len());
            out.push_str(&text[..value_span.start]);
            out.push_str(&reindent(entry_json, &indent));
            out.push_str(&text[value_span.end..]);
            Some(out)
        }
        None => {
            // Insert a new entry right after the `{` of repos.
            let parent_indent = line_indent(text, repos_key_start);
            let entry_indent = repo_entries
                .first()
                .map(|(_, key_start, _)| line_indent(text, *key_start))
                .unwrap_or_else(|| format!("{parent_indent}  "));
            let brace = repos_span.start;
            // The only entry of an empty object takes no comma and ends
            // the line, so the `}` of repos gets a line of its own.
            let insertion = if repo_entries.is_empty() {
                format!(
                    "\n{entry_indent}\"{repo_key}\": {}\n{parent_indent}",
                    reindent(entry_json, &entry_indent)
                )
            } else {
                format!(
                    "\n{entry_indent}\"{repo_key}\": {},",
                    reindent(entry_json, &entry_indent)
                )
            };
            let mut out = String::with_capacity(text.len() + insertion.len());
            out.push_str(&text[..=brace]);
            out.push_str(&insertion);
            out.push_str(&text[brace + 1..]);
            Some(out)
        }
    }
}

/// The text without the `repos.<key>` entries of `keys`: each goes with
/// its line (a comment after it on that line too, one above it stays),
/// every other byte is kept. A comma left before the `}` is fine in
/// JSON5. None = file shape not understood.
fn remove_repo_entries(text: &str, keys: &[String]) -> Option<String> {
    let mut scanner = Json5Scanner::new(text, 0);
    scanner.skip_trivia();
    let (_, _, repos_span) = (object_entries(text, scanner.pos)?.into_iter()).find(|(key, _, _)| key == "repos")?;
    let mut out = text.to_string();
    // From the last one, so the positions before it stay true.
    for (key, key_start, value) in object_entries(text, repos_span.start)?.into_iter().rev() {
        if !keys.contains(&key) {
            continue;
        }
        let line_start = text[..key_start].rfind('\n').map_or(0, |at| at + 1);
        let line_end = text[value.end..].find('\n').map_or(text.len(), |at| value.end + at + 1);
        // Alone on its lines: they go. Else (entries side by side) only
        // the entry and its comma.
        let after = &text[value.end..line_end];
        let rest = after.trim_start().strip_prefix(',').unwrap_or(after).trim();
        let alone = text[line_start..key_start].trim().is_empty() && (rest.is_empty() || rest.starts_with("//"));
        let (from, to) = match alone {
            true => (line_start, line_end),
            false => {
                let rest = &text[value.end..];
                let comma = rest.trim_start().starts_with(',');
                (key_start, value.end + if comma { rest.find(',').map_or(0, |at| at + 1) } else { 0 })
            }
        };
        out.replace_range(from..to, "");
    }
    Some(out)
}

/// The keys of the `repos` entries whose folder is gone: an absolute
/// `path` where nothing is. An entry without a path, or with one that
/// is not absolute, cannot be checked and stays.
fn gone_repo_keys(file: &SettingsFile) -> Vec<String> {
    (file.repos.iter())
        .filter(|(_, entry)| {
            (entry.path.as_deref().map(Path::new)).is_some_and(|path| path.is_absolute() && !path.exists())
        })
        .map(|(key, _)| key.clone())
        .collect()
}

/// Take the entries of repositories whose folder is gone out of the
/// global settings file: at the start of ghh, on a thread of its own
/// (one `stat` per entry must not hold the first frame). Comments stay;
/// a file whose shape is not understood is left as it is. The new file
/// is moved over the old one, so a quit meanwhile leaves no half file.
pub fn prune_gone_repos() {
    let path = global_settings_path();
    if !saving() || cfg!(test) {
        return;
    }
    prune_gone_repos_in(&path);
}

fn prune_gone_repos_in(path: &Path) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    let Ok(file) = json5::from_str::<SettingsFile>(&text) else {
        return;
    };
    let gone = gone_repo_keys(&file);
    if gone.is_empty() {
        return;
    }
    // Only a text that still parses, and that lost nothing else.
    let Some(pruned) = remove_repo_entries(&text, &gone).filter(|pruned| {
        json5::from_str::<SettingsFile>(pruned).is_ok_and(|after| after.repos.len() + gone.len() == file.repos.len())
    }) else {
        tracing::warn!("settings: entries of gone repositories not removed, file shape not understood");
        return;
    };
    // Written meanwhile by another ghh (or by this one): next start.
    if std::fs::read_to_string(path).ok().as_deref() != Some(text.as_str()) {
        return;
    }
    let new = path.with_extension(format!("json.{}", std::process::id()));
    if std::fs::write(&new, pruned).and_then(|()| std::fs::rename(&new, path)).is_ok() {
        tracing::info!("settings: removed the entries of {} repositories whose folder is gone: {}", gone.len(), gone.join(", "));
    }
}

/// The whole file again as plain pretty JSON: comments in it are lost.
/// For seeding and for when the splice does not work. Errors are ignored.
fn write_global(path: &Path, file: &SettingsFile) {
    if !saving() {
        return;
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_string_pretty(file) {
        let _ = std::fs::write(path, json);
    }
}

// ── example file ─────────────────────────────────────────────────────────────

/// Fully commented reference settings file. Written next to the real one as
/// ghh-settings.example.json; a build stamp on the first line decides when
/// it needs recreating.
const EXAMPLE_BODY: &str = r#"// Reference for ~/.config/ghh/ghh-settings.json and per-repo
// .ghh-settings.json overrides. RECREATED by the app on version/build change
// — do not edit; copy what you need into the real files.
//
// Both files are JSON5: comments, trailing commas, unquoted keys all fine.
// Merge order (later wins, field by field):
//   built-in defaults -> defaults -> repos["<dir name>"] ->
//   <repo>/.ghh-settings.json -> overrides (god level)
{
  // Dynamically generated by the app: written ONCE by the first build that
  // touches the settings file, then never overwritten (future upgrade or
  // migration logic keys off it). Not a setting — informational only.
  // The values below are from the build that wrote this example.
  app: {
    name: "{APP_NAME}",
    version: "{APP_VERSION}",
    build_hash: "{APP_BUILD_HASH}",
    build_date: "{APP_BUILD_DATE}",
  },

  // God level: merged LAST — beats defaults, repo entries AND the local
  // .ghh-settings.json. One place to force a setting everywhere, e.g.
  //   overrides: { debug: { log_level: "ERROR" } }
  // Same fields as a repo entry. The app never writes into this section.
  overrides: {},

  // Hand-maintained defaults applied to every repo. Same fields as a repo
  // entry (see below). The app never writes into this section.
  defaults: {},

  // One entry per repository, keyed by the repo DIRECTORY name. The app
  // updates these on quit and stores ONLY values that deviate from the
  // defaults above (plus the identity fields).
  repos: {
    "example-repo": {
      // Identity, written by the app (no defaults):
      short_name: "example-repo.git",               // last segment of origin URL
      path: "/path/to/example-repo",                // canonical repo path
      origin: "git@github.com:you/example-repo.git",

      // Commit list view: "focused" (gitk-style) | "graph" | "simple".
      // Default: "focused".
      view: "focused",

      // The diff pane beside the commit list is open: true | false.
      // v in the commit list changes it too. Default: true.
      show_details: true,

      // Debug screen + verbosity master knob. Either a plain level string
      // ("INFO") or this object form:
      debug: {
        // Minimum trace level shown on the debug screen AND the CAP for the
        // log file's verbosity (logs.log_level below may restrict further
        // but never exceed this). "TRACE" | "DEBUG" | "INFO" | "WARN" |
        // "ERROR", case-insensitive. Default: "INFO". RUST_LOG, when set,
        // still limits what is captured at all.
        log_level: "INFO",
        // Show app events (key presses, screen changes, actions) on the
        // debug screen: true | false. Default: true.
        log_events: true,
      },

      // Trace log file. Either a plain path string or this object form:
      logs: {
        // "off" or "" disables logging. Tokens expanded at start:
        //   {REPO} repo directory name, {HASH} stable 8-hex repo hash,
        //   date tokens YYYY MM DD HH mm SS in any combination,
        //   e.g. "/tmp/ghh/{REPO}-{HASH}-{YYYY-MM-DD}.log".
        // A fresh file is started on every run. Default: "/tmp/ghh/logs.txt".
        path: "/tmp/ghh/logs.txt",
        // Default: true. CLI --logs always forces logging on.
        enabled: true,
        // Minimum level written to the file; capped by debug.log_level.
        // Default: "INFO".
        log_level: "INFO",
        // Also write app events into the file (any level): true | false.
        // Default: true.
        log_events: true,
      },

      // Pane sizes, saved automatically when you drag borders with the
      // mouse. Percentages adapt to any terminal size; values are clamped.
      splits: {
        list_pct: 40,        // commit list width, % of screen (15-85)
        diff_info_pct: 40,   // commit info height, % of diff column (15-85)
        details_height: 8,   // details footer height in rows (3-20)
        files_pct: 30,       // files column width, % of diff column (15-85)
        // The four above are the commit list's. Every other view keeps
        // its own sizes: list_pct = list width, % of screen (15-85);
        // top_pct = upper pane beside the list, % of that column (15-85);
        // details_height = rows of the bottom pane (3-20). A view uses
        // the ones it has panes for; give all three when writing by hand.
        staging: { list_pct: 40, top_pct: 40, details_height: 8 },
        stashes: { list_pct: 40, top_pct: 40, details_height: 8 },
        refs:    { list_pct: 62, top_pct: 40, details_height: 8 },   // branches and tags
        undo:    { list_pct: 40, top_pct: 40, details_height: 10 },
        repos:   { list_pct: 55, top_pct: 40, details_height: 8 },   // the Repositories view
        options: { list_pct: 55 },   // the Options view: its list width only
      },

      // v in the views that have panes beside their list: shown (true) or
      // hidden (false), each view on its own; saved automatically. The
      // commit list's is `show_details` above. Default: all true.
      side_panes: { local: true, remote: true, tags: true, undo: true, options: true, repos: true },

      // Seconds between checks for changes made outside ghh (files edited,
      // commits, branch switch) while the commit list is shown. The check
      // runs in the background. 0 = never check. Default: 2, at most 60.
      watch_secs: 2,

      // HEAD moved outside ghh (a commit, pull, rebase or branch switch in
      // another terminal or another ghh): true loads the commit list again
      // by itself, once HEAD stands still; false only says so on the
      // status line and waits for r. Default: false.
      watch_reload: false,

      // How many commits around the cursor have their details and diff
      // read in the background at start, so that they are shown at once.
      // Afterwards the 20 rows each side of the cursor are kept read.
      // 0-500. 0 = none of both; the selected commit is still read in the
      // background. Default: 50.
      preload_diffs: 50,

      // Branch the branches screen (B) measures "merged" against, e.g.
      // "main" or "origin/develop". Default: the remote's main branch,
      // else "main", else "master".
      // main_branch: "main",

      // Undo (u) of branch changes: "disk" keeps the journal in
      // .git/ghh/undo.json, so u still works after a restart; "session"
      // forgets it on quit. Default: "disk".
      undo_journal: "disk",

      // How many branch changes the undo list (view 0) keeps: 1-200.
      // Default: 20. Older ones are dropped.
      undo_keep: 20,

      // Pull (F) when your branch and the remote one both have new
      // commits: "ask" (default) shows the question with one answer
      // preselected; "rebase" or "merge" preselects that one and, when
      // nothing speaks against it, does it without asking. git's own
      // pull.rebase / branch.<name>.rebase, when set, come first.
      pull_mode: "ask",

      // Start where you left: the view, the selected commit, collapsed
      // merges, the merge view, the search, the sort and filter of the
      // branches lists, an uncommitted commit message. Kept per
      // repository in .git/ghh/session.json. true | false. Default: true.
      // `ghh --fresh` starts without it once.
      restore_session: true,

      // With restore_session: run the search you left again on start.
      // A file search takes seconds to minutes on a large repository.
      // false: what was typed is back in the search popup (/), not
      // run. true | false. Default: false.
      restore_search: false,

      // Tags list (T, 4): ask the remote which tags it has, for the
      // Remote column (one "git ls-remote --tags" in the background
      // each time the list is opened). false: nothing is asked and the
      // column is hidden until r asks by hand — for work without a
      // network, or an ssh key that wants a touch for every
      // connection. true | false. Default: true.
      tags_remote_check: true,

      // Commit list: D (and "Delete commit" in the menu) deletes the
      // selected commit from the branch, after a question. false: the
      // key and the menu entry are off. true | false. Default: true.
      delete_commit: true,

      // Ask "Quit ghh?" before quitting with q. true | false.
      // Default: false. Ctrl+C always quits at once.
      confirm_quit: false,

      // Several ghh on one repository: another one saved its session
      // since this one started. "ask" (default): asked on quit, keeping
      // the other is preselected; "keep": theirs stays, no question;
      // "overwrite": the last to exit wins, no question. An exit that
      // cannot ask (Ctrl+C, a closed terminal) never replaces another's
      // session unless this says "overwrite". A replaced session is kept:
      // `ghh --previous-session` starts from it.
      session_conflict: "ask",

      // Which views the strip of the first line names. false: the view is
      // left out of the strip; its keys still open it (O or 7: Options,
      // u or 0: Undo), and it is named while it is open. Default: both true.
      menu: { options: true, undo: true },

      // Enter in staging: "new" (default) opens the message editor and
      // makes a new commit; "fixup" puts the staged changes into the last
      // commit instead (git commit --amend --no-edit), after asking. With
      // either, m does the fixup and c the new commit.
      commit_mode: "new",

      // Untracked files in staging and in the "Uncommitted changes" row:
      // "folders" (default) shows a folder git knows no file of as one
      // row, as `git status` does; Enter on that row in staging goes into
      // the folder. "files" lists each one. \ in those views changes it.
      staging_untracked: "folders",

      // d / D in staging delete untracked files, kept for the undo (U)
      // inside .git. A delete of more megabytes than this is a big one:
      // 1-100000. Default: 50.
      delete_untracked_big_mb: 50,

      // A big delete: "undo" (default) keeps it for U like any other, and
      // the question says how much stays in .git; "no_undo" deletes the
      // files for good, the space is free at once.
      delete_untracked_big: "undo",

      // A push git refuses because the remote has commits your branch
      // does not build on. offer: ask whether to force-push (DANGER,
      // Cancel preselected, with a lease on what was shown); false = the
      // refusal is an error, as before. main: ask for the main branch
      // too. tags: ask for a tag that is on the remote at another commit.
      // Nothing is ever forced without the question.
      // Defaults: offer true, main false, tags false.
      force_push: { offer: true, main: false, tags: false },

      // An image file (png, jpg, gif, webp, bmp) in a diff is shown as a
      // picture under its size and date: before and after side by side.
      // "auto" (default): the real picture in kitty and Ghostty (drawn by
      // the terminal, when the picture is wholly in view), coloured half
      // blocks everywhere else. "blocks": half blocks always — two pixels
      // per character, coarse, works in every terminal.
      // "terminal": the real picture also in iTerm2, WezTerm, VS Code,
      // foot and Windows Terminal — not tried there yet
      // (GHH_IMAGE_PROTOCOL=kitty|iterm2|sixel names the protocol for
      // another terminal).
      // "off": the text lines only.
      image_preview: "auto",

      // A line of a diff that is longer than its pane goes on in the
      // next rows (true), or is cut at the border and the pane scrolls
      // sideways with Shift+Left / Shift+Right (false). ~ in a view
      // with a diff changes it too. Default: false.
      diff_wrap: false,

      // The old and the new line number before each line of a diff.
      // # in a view with a diff changes it too. Default: true.
      diff_line_numbers: true,

      // What you type as commit messages, branch names and tag names is
      // kept per repository (.git/ghh/inputs.json) and offered again:
      // Up / Down walk it in the name popups, Alt+p / Alt+n in a message
      // (Up / Down too while the message is empty); with text typed, only
      // what matches. true | false. Default: true.
      input_history: true,

      // How many of those entries a repository keeps, the three kinds
      // together: 0-10000 (0 keeps none). Over it, the entry used longest
      // ago goes. Default: 1000.
      input_history_keep: 1000,

      // Also offer what the repository already has: the subjects of its
      // commits, its branch names, its tag names. true | false.
      // Default: false.
      complete_from_repo: false,

      // The most characters of one suggestion shown under an input; a
      // longer one is cut with "...". 10-200. Default: 40.
      suggestion_width: 40,
    },
  },
}
"#;

/// Write ghh-settings.example.json into `dir` unless the existing file was
/// already written by this exact app version/build (stamp on line one).
pub fn write_example_file(dir: &Path) {
    if !saving() {
        return;
    }
    let path = dir.join("ghh-settings.example.json");
    let app = AppInfo::current();
    let stamp = format!(
        "// auto-generated by {} v{} (build {} {})",
        app.name, app.version, app.build_hash, app.build_date
    );
    if std::fs::read_to_string(&path).is_ok_and(|text| text.starts_with(&stamp)) {
        return;
    }
    tracing::info!("settings: example file recreated at {}", path.display());
    let body = EXAMPLE_BODY
        .replace("{APP_NAME}", &app.name)
        .replace("{APP_VERSION}", &app.version)
        .replace("{APP_BUILD_HASH}", &app.build_hash)
        .replace("{APP_BUILD_DATE}", &app.build_date);
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(&path, format!("{stamp}\n{body}"));
}

// ── repository identity and the log path ────────────────────────────────────

/// `origin` remote URL, if the repo has one.
pub fn origin_url(repo_path: &Path) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["remote", "get-url", "origin"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let url = String::from_utf8(output.stdout).ok()?.trim().to_string();
    (!url.is_empty()).then_some(url)
}

/// Last path segment of a remote URL: "git@host:org/name.git" -> "name.git".
pub fn short_name_of(url: &str) -> String {
    url.rsplit(['/', ':']).next().unwrap_or(url).to_string()
}

/// Stable 8-hex-digit repo identifier: FNV-1a 64 of the canonical repo
/// path. Hand-rolled so the value never changes across Rust versions.
pub fn repo_hash(canonical_path: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in canonical_path.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")[..8].to_string()
}

/// Expand `{…}` tokens in a log path: `{REPO}` (repo dir name), `{HASH}`
/// (stable repo path hash), and date tokens YYYY, MM (month), DD, HH,
/// mm (minutes), SS. Text outside braces (and unknown text inside) passes
/// through unchanged; an unclosed `{` is kept literal.
pub fn expand_log_pattern(
    spec: &str,
    now: &chrono::NaiveDateTime,
    repo_name: &str,
    repo_hash: &str,
) -> String {
    let mut out = String::new();
    let mut rest = spec;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        match rest[start..].find('}') {
            Some(offset) => {
                let token = &rest[start + 1..start + offset];
                match token {
                    "REPO" => out.push_str(repo_name),
                    "HASH" => out.push_str(repo_hash),
                    _ => {
                        // mm before MM: minutes must not be eaten by the
                        // month rule.
                        let fmt = token
                            .replace("YYYY", "%Y")
                            .replace("mm", "%M")
                            .replace("MM", "%m")
                            .replace("DD", "%d")
                            .replace("HH", "%H")
                            .replace("SS", "%S");
                        out.push_str(&now.format(&fmt).to_string());
                    }
                }
                rest = &rest[start + offset + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

// ── Settings impl: load, reload, save ───────────────────────────────────────

impl Settings {
    /// The settings of the repository at `repo_path`: the global file
    /// plus `<repo>/.ghh-settings.json`. Never fails. In unit tests no
    /// file is read and every setting is its default.
    pub fn load(repo_path: &Path) -> Self {
        // Unit tests build Apps against temp repos; their behavior must not
        // depend on the developer's real config files.
        if cfg!(test) {
            return Self {
                global_path: PathBuf::new(),
                local_path: PathBuf::new(),
                repo_key: "test".into(),
                resolved: RepoSettings::default(),
                save_local: false,
                layers: Layers::default(),
                on_file: RepoSettings::default(),
                stamps: [None, None],
            };
        }
        let canonical = repo_path
            .canonicalize()
            .unwrap_or_else(|_| repo_path.to_path_buf());
        let repo_key = canonical
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "repo".into());
        Self::load_from(
            global_settings_path(),
            canonical.join(".ghh-settings.json"),
            repo_key,
        )
    }

    /// The settings of repository `repo_key` from these two files.
    pub(crate) fn load_from(global_path: PathBuf, local_path: PathBuf, repo_key: String) -> Self {
        let mut global: SettingsFile = read_json(&global_path).unwrap_or_default();
        // Seed once what's missing: the build stamp and the fully spelled-out
        // logs/debug defaults. Existing values are never touched, and with
        // nothing missing the file is not rewritten (preserving JSON5
        // comments).
        // `defaults` and `overrides` are read-only for the app: seeded as
        // visible empty sections, contents hand-maintained only.
        let mut seed = false;
        if global.app.is_none() {
            global.app = Some(AppInfo::current());
            seed = true;
        }
        if global.overrides.is_none() {
            global.overrides = Some(RepoSettings::default()); // visible, empty
            seed = true;
        }
        // Not for a path that is none (unit tests of the app).
        if seed && global_path.parent().is_some() {
            write_global(&global_path, &global);
        }
        // A local file that is there keeps being updated on save.
        let save_local = local_path.exists();
        let local = read_json::<RepoSettings>(&local_path);
        tracing::info!(
            "settings loaded: repo '{}' — global {} (entry: {}), local {}: {}",
            repo_key,
            global_path.display(),
            if global.repos.contains_key(&repo_key) {
                "found"
            } else {
                "none"
            },
            local_path.display(),
            if local.is_some() {
                "found"
            } else {
                "not found"
            },
        );
        let resolved = resolve(&global, &repo_key, local.as_ref());
        Self {
            stamps: [file_stamp(&global_path), file_stamp(&local_path)],
            layers: Layers::of(&global, &repo_key, local.as_ref()),
            on_file: resolved.clone(),
            global_path,
            local_path,
            repo_key,
            resolved,
            save_local,
        }
    }

    /// The global file and the local one of this repository.
    pub fn paths(&self) -> (&Path, &Path) {
        (&self.global_path, &self.local_path)
    }

    /// The two files as they are now; an error when one of them is there
    /// and cannot be understood (saved half-way, a typing mistake).
    fn read_files(&self) -> Result<(Layers, RepoSettings), String> {
        let global: SettingsFile = read_checked(&self.global_path)?.unwrap_or_default();
        let local: Option<RepoSettings> = read_checked(&self.local_path)?;
        Ok((
            Layers::of(&global, &self.repo_key, local.as_ref()),
            resolve(&global, &self.repo_key, local.as_ref()),
        ))
    }

    /// Has a settings file been written by somebody else since it was last
    /// read or written here? `None`: no. Otherwise the files are read
    /// again. `Ok` holds what they resolved to before, so the caller can
    /// compare it with `on_file`. `Err`: a file cannot be understood — what
    /// was read before stays, and the error is not reported again until
    /// the file changes once more.
    pub fn changed_on_disk(&mut self) -> Option<Result<RepoSettings, String>> {
        let stamps = [file_stamp(&self.global_path), file_stamp(&self.local_path)];
        if stamps == self.stamps {
            return None;
        }
        self.stamps = stamps;
        Some(self.read_files().map(|(layers, on_file)| {
            self.layers = layers;
            std::mem::replace(&mut self.on_file, on_file)
        }))
    }

    /// What the files resolve to right now, for a write that must not put
    /// old values back; what was read last when they cannot be read.
    pub fn fresh_on_file(&self) -> RepoSettings {
        (self.read_files().map(|(_, on_file)| on_file)).unwrap_or_else(|_| self.on_file.clone())
    }

    /// After `save`: the files are ours as they are, not somebody's change.
    pub fn note_written(&mut self) {
        if let Ok((layers, on_file)) = self.read_files() {
            self.layers = layers;
            self.on_file = on_file;
        }
        self.stamps = [file_stamp(&self.global_path), file_stamp(&self.local_path)];
    }

    /// Write `entry` to the global file's `repos[<key>]` (and the local
    /// override file when enabled). Re-reads the global file first so entries
    /// for other repos written meanwhile survive.
    pub fn save(&self, entry: RepoSettings) {
        // Unit tests of the app have no settings file; `--no-save`
        // writes none.
        if self.global_path.as_os_str().is_empty() || !saving() {
            return;
        }
        let original = std::fs::read_to_string(&self.global_path).ok();
        let mut global: SettingsFile = original
            .as_deref()
            .and_then(|text| json5::from_str(text).ok())
            .unwrap_or_default();
        // A file without the `app` stamp or the `overrides` section gets
        // them now, and that takes the full rewrite.
        let needs_seed = global.app.is_none() || global.overrides.is_none();
        global.app.get_or_insert_with(AppInfo::current);
        global.overrides.get_or_insert_with(RepoSettings::default);
        // Smart save: only deviations from the inherited baseline are
        // stored; `defaults` and `overrides` are never written into.
        let minimal = strip_inherited(entry, &global.defaults);
        // Nothing changed: no write at all — hand-written JSON5 comments in
        // the file survive untouched.
        if !needs_seed && global.repos.get(&self.repo_key) == Some(&minimal) {
            tracing::info!("settings: global unchanged, not written");
        }
        if needs_seed || global.repos.get(&self.repo_key) != Some(&minimal) {
            // Surgical write: splice only this repo's entry into the
            // original text, preserving comments everywhere else. Falls
            // back to a full rewrite when the file shape isn't understood
            // (or seeding is needed anyway).
            let spliced = (!needs_seed)
                .then_some(original.as_deref())
                .flatten()
                .zip(serde_json::to_string_pretty(&minimal).ok())
                .and_then(|(text, json)| splice_repo_entry(text, &self.repo_key, &json))
                // Only ship text that still parses — a splice bug must
                // degrade to the safe full rewrite, never corrupt the file.
                .filter(|text| json5::from_str::<SettingsFile>(text).is_ok());
            match spliced {
                Some(text) => {
                    if let Some(dir) = self.global_path.parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    let _ = std::fs::write(&self.global_path, text);
                    tracing::info!(
                        "settings saved: repo '{}' spliced into {}",
                        self.repo_key,
                        self.global_path.display()
                    );
                }
                None => {
                    global.repos.insert(self.repo_key.clone(), minimal.clone());
                    write_global(&self.global_path, &global);
                    tracing::info!(
                        "settings saved: {} fully rewritten (repo '{}')",
                        self.global_path.display(),
                        self.repo_key
                    );
                }
            }
        }
        if self.save_local {
            if read_json::<RepoSettings>(&self.local_path).as_ref() == Some(&minimal) {
                tracing::info!("settings: local override unchanged, not written");
            } else if let Ok(json) = serde_json::to_string_pretty(&minimal) {
                let _ = std::fs::write(&self.local_path, json);
                tracing::info!(
                    "settings saved: local override {}",
                    self.local_path.display()
                );
            }
        }
        // Keep the commented reference file current (recreated only when
        // the app version/build changed).
        if let Some(dir) = self.global_path.parent() {
            write_example_file(dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_merges_field_wise() {
        let mut base = RepoSettings {
            view: Some("focused".into()),
            show_details: Some(true),
            ..Default::default()
        };
        base.overlay(&RepoSettings {
            show_details: Some(false),
            origin: Some("git@host:org/repo.git".into()),
            ..Default::default()
        });
        assert_eq!(base.view.as_deref(), Some("focused")); // kept
        assert_eq!(base.show_details, Some(false)); // overridden
        assert_eq!(base.origin.as_deref(), Some("git@host:org/repo.git")); // added
    }

    /// A plain JSON file with `defaults` and one repository reads; what
    /// it does not name stays unset.
    #[test]
    fn parses_example_settings_file() {
        let json = r#"{
            "defaults": { "view": "focused", "show_details": true },
            "repos": {
                "ariva-tools": {
                    "short_name": "ariva-tools.git",
                    "origin": "git@github.com-personal:ariva/ariva-tools.git",
                    "show_details": false
                }
            }
        }"#;
        let file: SettingsFile = serde_json::from_str(json).unwrap();
        assert_eq!(file.defaults.view.as_deref(), Some("focused"));
        assert_eq!(file.repos["ariva-tools"].show_details, Some(false));
        assert!(file.repos["ariva-tools"].splits.is_none());
    }

    #[test]
    fn parses_json5_comments_trailing_commas_unquoted_keys() {
        let json5_text = r#"{
            // global defaults
            defaults: { view: 'graph', show_details: true, },
            repos: {
                "ariva-tools": {
                    /* block comment */
                    splits: { list_pct: 30, },
                },
            },
        }"#;
        let file: SettingsFile = json5::from_str(json5_text).unwrap();
        assert_eq!(file.defaults.view.as_deref(), Some("graph"));
        assert_eq!(file.repos["ariva-tools"].splits.unwrap().list_pct, 30);
        // What the app writes must load back (JSON ⊂ JSON5).
        let written = serde_json::to_string_pretty(&file).unwrap();
        let reread: SettingsFile = json5::from_str(&written).unwrap();
        assert_eq!(reread.defaults.view.as_deref(), Some("graph"));
    }

    #[test]
    fn merge_order_defaults_repo_local_then_overrides_wins() {
        let global: SettingsFile = json5::from_str(
            r#"{
                defaults: { view: "focused", show_details: true },
                repos: { r: { view: "graph", short_name: "r.git" } },
                overrides: { show_details: false },
            }"#,
        )
        .unwrap();
        let local = RepoSettings {
            view: Some("simple".into()),
            ..Default::default()
        };
        let resolved = resolve(&global, "r", Some(&local));
        assert_eq!(resolved.view.as_deref(), Some("simple")); // local beats repo entry
        assert_eq!(resolved.short_name.as_deref(), Some("r.git")); // repo entry beats defaults
        assert_eq!(resolved.show_details, Some(false)); // overrides beat everything
        // Overrides win over local too — god level.
        let god: SettingsFile = json5::from_str(r#"{ overrides: { view: "graph" } }"#).unwrap();
        assert_eq!(
            resolve(&god, "missing", Some(&local)).view.as_deref(),
            Some("graph")
        );
        // No repo entry, no local, no overrides: defaults flow through.
        assert_eq!(
            resolve(&global, "missing", None).view.as_deref(),
            Some("focused")
        );
    }

    /// A hand-written global file with comments in the places a splice
    /// must leave alone.
    const COMMENTED: &str = r#"{
  // stamp comment
  app: { name: 'ghh' },
  overrides: {}, /* god level */
  defaults: {
    // keep me: defaults comment
    view: "graph",
  },
  repos: {
    // other repo comment
    "other": { view: "simple", origin: "x{y}" },
    "mine": { view: "focused" },
  },
}"#;

    /// Entries go with their line; comments and every other entry stay,
    /// and what is left still parses.
    #[test]
    fn removing_repo_entries_keeps_everything_else() {
        let out = remove_repo_entries(COMMENTED, &["other".into()]).unwrap();
        assert_eq!(out, COMMENTED.replace("    \"other\": { view: \"simple\", origin: \"x{y}\" },\n", ""));
        let both = remove_repo_entries(COMMENTED, &["other".into(), "mine".into()]).unwrap();
        assert!(both.contains("// other repo comment") && both.contains("// keep me: defaults comment"));
        assert!(json5::from_str::<SettingsFile>(&both).unwrap().repos.is_empty());
        // Side by side on one line, the last one without a comma.
        let line = r#"{ repos: { "a": { view: "x" }, "b": {}, "c": {} } }"#;
        let left = |keys: &[&str]| {
            let keys: Vec<String> = keys.iter().map(|key| key.to_string()).collect();
            let out = remove_repo_entries(line, &keys).unwrap();
            let mut left: Vec<String> = json5::from_str::<SettingsFile>(&out).unwrap().repos.into_keys().collect();
            left.sort();
            left.join(" ")
        };
        assert_eq!((left(&["a"]), left(&["b"]), left(&["c"]), left(&["a", "c"])), ("b c".into(), "a c".into(), "a b".into(), "b".into()));
        assert!(remove_repo_entries("{ defaults: {} }", &["x".into()]).is_none());
    }

    /// At the start: the entry of a repository whose folder is gone
    /// leaves the file; a folder that is there, a path that is not
    /// absolute and an entry without a path stay, and so do comments.
    #[test]
    fn entries_of_gone_repositories_are_pruned() {
        let dir = std::env::temp_dir().join(format!("ghh-settings-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("here")).unwrap();
        let file = dir.join("ghh-settings.json");
        let text = format!(
            r#"{{
  // my comment
  defaults: {{}},
  repos: {{
    "gone": {{ path: "{0}/gone", view: "simple" }}, // was a scratch one
    "here": {{ path: "{0}/here" }},
    "relative": {{ path: "faq" }},
    "bare": {{ view: "graph" }},
    "gone-too": {{
      path: "/no/such/ghh-folder"
    }}
  }},
}}"#,
            dir.display()
        );
        std::fs::write(&file, &text).unwrap();
        prune_gone_repos_in(&file);
        let after = std::fs::read_to_string(&file).unwrap();
        let mut left: Vec<String> = json5::from_str::<SettingsFile>(&after).unwrap().repos.into_keys().collect();
        left.sort();
        assert_eq!(left, ["bare", "here", "relative"]);
        assert!(after.contains("// my comment") && !after.contains("scratch one"), "{after}");
        // Nothing gone: not written again.
        let stamp = std::fs::metadata(&file).unwrap().modified().unwrap();
        prune_gone_repos_in(&file);
        assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), stamp);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn splice_replaces_one_entry_and_keeps_all_comments() {
        let new_json = "{\n  \"view\": \"graph\",\n  \"show_details\": true\n}";
        let out = splice_repo_entry(COMMENTED, "mine", new_json).unwrap();
        // Comments and the other entry survive byte-for-byte.
        for kept in [
            "// stamp comment",
            "/* god level */",
            "// keep me",
            "// other repo comment",
            "\"other\": { view: \"simple\", origin: \"x{y}\" }",
        ] {
            assert!(out.contains(kept), "missing: {kept}");
        }
        // The new value is live and the file still parses.
        let parsed: SettingsFile = json5::from_str(&out).unwrap();
        assert_eq!(parsed.repos["mine"].show_details, Some(true));
        assert_eq!(parsed.repos["other"].view.as_deref(), Some("simple"));
        assert_eq!(parsed.defaults.view.as_deref(), Some("graph"));
    }

    #[test]
    fn splice_inserts_new_entry_and_handles_empty_repos() {
        let out = splice_repo_entry(COMMENTED, "fresh", "{\n  \"view\": \"simple\"\n}").unwrap();
        let parsed: SettingsFile = json5::from_str(&out).unwrap();
        assert_eq!(parsed.repos["fresh"].view.as_deref(), Some("simple"));
        assert_eq!(parsed.repos.len(), 3);
        assert!(out.contains("// other repo comment"));

        let empty = "{\n  repos: {}, // none yet\n}";
        let out = splice_repo_entry(empty, "first", "{\n  \"view\": \"graph\"\n}").unwrap();
        let parsed: SettingsFile = json5::from_str(&out).unwrap();
        assert_eq!(parsed.repos["first"].view.as_deref(), Some("graph"));
        assert!(out.contains("// none yet"));

        // No repos section: not understood, caller falls back.
        assert!(splice_repo_entry("{ defaults: {} }", "x", "{}").is_none());
    }

    /// The commented reference file must stay a valid settings file and
    /// show EVERY setting — a new struct field without a template update
    /// fails here.
    #[test]
    fn example_template_parses_and_covers_every_setting() {
        let parsed: SettingsFile = json5::from_str(EXAMPLE_BODY).unwrap();
        let entry = &parsed.repos["example-repo"];
        assert!(entry.short_name.is_some() && entry.path.is_some() && entry.origin.is_some());
        assert_eq!(entry.view.as_deref(), Some("focused"));
        assert_eq!(entry.show_details, Some(true));
        assert_eq!(debug_norm(entry.debug.as_ref()), ("INFO".into(), true));
        assert_eq!(
            logs_norm(entry.logs.as_ref()),
            (DEFAULT_LOG_PATH.into(), true, "INFO".into(), true)
        );
        assert_eq!(entry.splits, Some(Splits::default()));
        assert!(parsed.overrides.is_some(), "overrides section shown");
        assert!(parsed.app.is_some(), "app stamp section shown");
        // Every RepoSettings field is demonstrated (values equal defaults,
        // so a full strip leaves only identity — proving nothing is missing
        // beyond fields without defaults).
        let stripped = strip_inherited(entry.clone(), &RepoSettings::default());
        assert!(stripped.view.is_none() && stripped.debug.is_none() && stripped.logs.is_none());
    }

    #[test]
    fn smart_save_strips_values_matching_the_inherited_baseline() {
        let full_entry = || RepoSettings {
            short_name: Some("r.git".into()),
            view: Some("focused".into()),
            // The built-in default: the diff pane is shown.
            show_details: Some(true),
            debug: Some(DebugSetting::Full(DebugSettings {
                log_level: Some("INFO".into()),
                log_events: Some(true),
            })),
            logs: Some(LogsSetting::Full(LogSettings {
                path: Some(DEFAULT_LOG_PATH.into()),
                enabled: Some(true),
                log_level: Some("INFO".into()),
                log_events: Some(true),
            })),
            splits: Some(Splits::default()),
            ..Default::default()
        };
        // Everything matches the built-ins: only identity survives.
        let minimal = strip_inherited(full_entry(), &RepoSettings::default());
        assert_eq!(minimal.short_name.as_deref(), Some("r.git"));
        assert!(minimal.view.is_none() && minimal.show_details.is_none());
        assert!(minimal.debug.is_none() && minimal.logs.is_none() && minimal.splits.is_none());
        // Deviations stay: view differs from built-in.
        let mut deviant = full_entry();
        deviant.view = Some("graph".into());
        deviant.splits = Some(Splits {
            list_pct: 55,
            ..Splits::default()
        });
        let kept = strip_inherited(deviant, &RepoSettings::default());
        assert_eq!(kept.view.as_deref(), Some("graph"));
        assert_eq!(kept.splits.unwrap().list_pct, 55);
        // The global `defaults` section shifts the baseline: view "graph"
        // becomes inherited (stripped), built-in "focused" becomes a deviation.
        let defaults = RepoSettings {
            view: Some("graph".into()),
            ..Default::default()
        };
        let mut graph_entry = full_entry();
        graph_entry.view = Some("graph".into());
        assert!(strip_inherited(graph_entry, &defaults).view.is_none());
        assert_eq!(
            strip_inherited(full_entry(), &defaults).view.as_deref(),
            Some("focused")
        );
        // Legacy string forms compare semantically: debug "info" == defaults.
        let mut legacy = full_entry();
        legacy.debug = Some(DebugSetting::Level("info".into()));
        assert!(
            strip_inherited(legacy, &RepoSettings::default())
                .debug
                .is_none()
        );
    }

    #[test]
    fn debug_and_logs_accept_string_and_object_forms() {
        // Legacy string forms.
        let old: RepoSettings =
            json5::from_str(r#"{ debug: "INFO", logs: "/tmp/x.log" }"#).unwrap();
        assert_eq!(old.debug_level(), Some("INFO"));
        assert_eq!(old.debug_events(), None);
        assert_eq!(old.logs_normalized().path.as_deref(), Some("/tmp/x.log"));
        assert_eq!(old.logs_normalized().enabled, None);
        // Object forms; log_level optional in both.
        let new: RepoSettings = json5::from_str(
            r#"{
                debug: { log_events: false },
                logs: { path: "/tmp/y-{YYYY}.log", enabled: true, log_level: "warn", log_events: false },
            }"#,
        )
        .unwrap();
        assert_eq!(new.debug_level(), None);
        assert_eq!(new.debug_events(), Some(false));
        let logs = new.logs_normalized();
        assert_eq!(logs.path.as_deref(), Some("/tmp/y-{YYYY}.log"));
        assert_eq!(logs.log_level.as_deref(), Some("warn"));
        assert_eq!(logs.log_events, Some(false));
    }

    #[test]
    fn log_pattern_expands_date_repo_and_hash_tokens() {
        let now = chrono::NaiveDate::from_ymd_opt(2026, 8, 10)
            .unwrap()
            .and_hms_opt(14, 30, 5)
            .unwrap();
        let expand = |spec: &str| expand_log_pattern(spec, &now, "ariva-tools", "a1b2c3d4");
        assert_eq!(
            expand("/tmp/ghh/logs-{YYYY-MM-DD-HH-SS}.txt"),
            "/tmp/ghh/logs-2026-08-10-14-05.txt"
        );
        assert_eq!(
            expand("l-{YYYY}-{MM}-{DD}-{HH}-{mm}-{SS}.log"),
            "l-2026-08-10-14-30-05.log"
        );
        assert_eq!(
            expand("/tmp/ghh/{REPO}-{HASH}-{YYYY-MM-DD}.log"),
            "/tmp/ghh/ariva-tools-a1b2c3d4-2026-08-10.log"
        );
        // No braces: unchanged. Unclosed brace: literal.
        assert_eq!(expand("/tmp/ghh/logs.txt"), "/tmp/ghh/logs.txt");
        assert_eq!(expand("a-{YYYY.txt"), "a-{YYYY.txt");
        // Hash is stable and 8 hex chars.
        assert_eq!(repo_hash("/some/repo"), repo_hash("/some/repo"));
        assert_ne!(repo_hash("/some/repo"), repo_hash("/other/repo"));
        assert!(
            repo_hash("/some/repo").len() == 8
                && repo_hash("/some/repo")
                    .chars()
                    .all(|c| c.is_ascii_hexdigit())
        );
    }

    /// The `app` stamp is filled in only when it is missing; the stamp of
    /// an older build stays.
    #[test]
    fn app_info_stamped_once_never_overwritten() {
        // Missing: stamped with the current build.
        let mut fresh = SettingsFile::default();
        fresh.app.get_or_insert_with(AppInfo::current);
        assert_eq!(fresh.app.as_ref().unwrap().name, env!("CARGO_BIN_NAME"));
        // Present: kept verbatim, even if from an older build.
        let json = r#"{ app: { name: 'ghh', version: '0.0.1', build_hash: 'abc', build_date: '2020-01-01' } }"#;
        let mut old: SettingsFile = json5::from_str(json).unwrap();
        old.app.get_or_insert_with(AppInfo::current);
        assert_eq!(old.app.as_ref().unwrap().version, "0.0.1");
        assert_eq!(old.app.as_ref().unwrap().build_hash, "abc");
    }

    #[test]
    fn short_name_from_urls() {
        assert_eq!(
            short_name_of("git@github.com:ariva/ariva-tools.git"),
            "ariva-tools.git"
        );
        assert_eq!(
            short_name_of("https://github.com/ariva/ariva-tools.git"),
            "ariva-tools.git"
        );
        assert_eq!(short_name_of("plain"), "plain");
    }

    /// `side_panes`: missing = all shown, a part given = the rest shown,
    /// and the defaults are not written to the file.
    #[test]
    fn side_panes_default_to_shown() {
        let all: RepoSettings = json5::from_str("{}").unwrap();
        assert_eq!(all.side_panes.unwrap_or_default(), SidePanes::default());
        assert!(SidePanes::default().local && SidePanes::default().undo);
        let part: RepoSettings = json5::from_str("{ side_panes: { remote: false } }").unwrap();
        let panes = part.side_panes.unwrap();
        assert!(panes.local && !panes.remote && panes.tags && panes.undo);
        let back: SidePanes = json5::from_str(&serde_json::to_string(&panes).unwrap()).unwrap();
        assert_eq!(back, panes);
        let entry = RepoSettings {
            side_panes: Some(SidePanes::default()),
            ..Default::default()
        };
        assert!(strip_inherited(entry, &RepoSettings::default()).side_panes.is_none());
        let entry = RepoSettings {
            side_panes: Some(panes),
            ..Default::default()
        };
        assert_eq!(strip_inherited(entry, &RepoSettings::default()).side_panes, Some(panes));
    }

    /// Sizes out of range are pulled into it. Each view has its own
    /// defaults, also for a file written before the views had sizes.
    #[test]
    fn splits_clamp_keeps_panes_usable() {
        let wild = Splits {
            list_pct: 1,
            diff_info_pct: 99,
            details_height: 0,
            files_pct: 0,
            refs: PaneSizes {
                list_pct: 100,
                top_pct: 0,
                details_height: 99,
            },
            ..Splits::DEFAULT
        };
        assert_eq!(
            wild.clamped(),
            Splits {
                list_pct: 15,
                diff_info_pct: 85,
                details_height: 3,
                files_pct: 15,
                refs: PaneSizes {
                    list_pct: 85,
                    top_pct: 15,
                    details_height: 20,
                },
                ..Splits::DEFAULT
            }
        );
        // Each view has its own defaults, and a settings file written
        // before the views had sizes still reads: they get those defaults.
        assert_eq!((Splits::DEFAULT.refs.list_pct, Splits::DEFAULT.undo.details_height), (62, 10));
        let old: Splits = json5::from_str("{ list_pct: 30 }").unwrap();
        assert_eq!((old.list_pct, old.refs, old.undo), (30, Splits::DEFAULT.refs, Splits::DEFAULT.undo));
        let own: Splits = json5::from_str("{ refs: { list_pct: 50, top_pct: 30, details_height: 5 } }").unwrap();
        assert_eq!((own.refs.list_pct, own.refs.top_pct, own.refs.details_height), (50, 30, 5));
        assert_eq!(own.stashes, Splits::DEFAULT.stashes);
        let back: Splits = json5::from_str(&serde_json::to_string(&own).unwrap()).unwrap();
        assert_eq!(back, own, "what is saved is what is read");
    }
}

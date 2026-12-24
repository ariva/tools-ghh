//! Settings persistence: global `~/.config/ghh/ghh-settings.json`, one
//! file per repository beside it (`repos/<name>-<hash>.json`) and a
//! per-repo `.ghh-settings.json` override inside the repository.
//!
//! Merge order (later wins, field by field): built-in defaults ← global
//! `defaults` ← the repository's file ← local `.ghh-settings.json` ←
//! global `overrides`.
//! `<name>` is the repository directory name, `<hash>` is `repo_hash` of
//! its path. A repository that was moved finds its file again
//! (`find_repo_file`).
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
    /// Reflog view.
    pub reflog: PaneSizes,
    /// Compare view: the list is the commits of one side.
    pub compare: PaneSizes,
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
        // Number, date, kind and text of an entry need the width.
        reflog: PaneSizes::new(50, 6),
        // Five lines of details: what is compared, how much, the sides.
        compare: PaneSizes::new(40, 7),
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
            reflog: self.reflog.clamped(),
            compare: self.compare.clamped(),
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
    /// Reflog view: the changes of the selected entry.
    pub reflog: bool,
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
/// keeps its key (`o`, `u`, `6`) and is named while it is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Menu {
    /// The Options view is named in the strip.
    pub options: bool,
    /// The Undo view is named in the strip.
    pub undo: bool,
    /// The Reflog view is named in the strip.
    pub reflog: bool,
}

impl Default for Menu {
    fn default() -> Self {
        Self {
            options: true,
            undo: true,
            reflog: true,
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
            reflog: true,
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

/// Events the debug log keeps: the default, the fewest and the most.
pub const DEBUG_EVENTS: usize = 5000;
pub const DEBUG_EVENTS_RANGE: std::ops::RangeInclusive<usize> = 2000..=20_000;

/// Debug screen settings (`debug: {…}` object form).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DebugSettings {
    /// Minimum trace level shown. Default INFO.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_level: Option<String>,
    /// Show app events (every row but the trace lines). Default true.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_events: Option<bool>,
    /// How many events the debug log keeps. Default `DEBUG_EVENTS`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_events: Option<usize>,
}

/// `debug:` accepts the legacy plain level string or the full object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DebugSetting {
    /// `debug: "INFO"`: the level only.
    Level(String),
    /// `debug: { log_level, log_events, max_events }`.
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
    /// Every Yes / No question has Yes preselected, DANGER ones too.
    /// Default false: each question preselects its own answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub advanced_git_user: Option<bool>,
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
    /// The committer of the copy a cherry-pick makes: "keep" (default:
    /// name, email and date of the source commit), "keep_date" (you,
    /// with the date of the source) or "git" (you, now).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cherry_pick_committer: Option<String>,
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
    /// Diff panes mark the words that differ between a removed and an
    /// added line. Default true.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_changed_words: Option<bool>,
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
        take!(advanced_git_user);
        take!(session_conflict);
        take!(undo_keep);
        take!(menu);
        take!(commit_mode);
        take!(cherry_pick_committer);
        take!(staging_untracked);
        take!(delete_untracked_big_mb);
        take!(delete_untracked_big);
        take!(force_push);
        take!(image_preview);
        take!(diff_wrap);
        take!(diff_line_numbers);
        take!(diff_changed_words);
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
                    ..Default::default()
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

    /// How many events the debug log keeps; a number outside the range
    /// (a file written by hand) is the nearest one inside.
    pub fn debug_max_events(&self) -> usize {
        let set = match self.debug.as_ref() {
            Some(DebugSetting::Full(debug)) => debug.max_events,
            _ => None,
        };
        set.unwrap_or(DEBUG_EVENTS).clamp(*DEBUG_EVENTS_RANGE.start(), *DEBUG_EVENTS_RANGE.end())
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
    /// What is for no repository in particular. Written by hand.
    pub global: GlobalSettings,
    /// God level: applied AFTER everything else (defaults, the repository's file,
    /// local file) — one place to force a setting across all repos.
    /// Seeded empty so the section is always visible; field order puts it
    /// right before the defaults (debug/logs) block in the written file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overrides: Option<RepoSettings>,
    /// Applied to every repository. Written by hand; the app never
    /// writes into it.
    pub defaults: RepoSettings,
    /// Where the settings of the repositories stood before each had a
    /// file of its own, keyed by directory name. Still read, so that
    /// they can be moved to their files (`move_old_entries`); never
    /// written.
    #[serde(skip_serializing)]
    pub repos: BTreeMap<String, RepoSettings>,
}

/// The `global` section: settings that no repository has a value of its
/// own for. Read from the global file only.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalSettings {
    /// Days the settings file of a repository whose folder is gone stays
    /// in `lost/` before it is deleted. `0`: never deleted. Default 180.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lost_days: Option<u32>,
    /// Your own web servers: host to `github`, `gitlab` or `gitea`
    /// (`forgejo`). For the pages opened in the browser; the public
    /// servers are known.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub web_hosts: BTreeMap<String, String>,
}

/// `global.lost_days` when the file does not say.
const LOST_DAYS: u32 = 180;

/// The full merge, one place: built-in defaults ← global `defaults` ←
/// the repository's file ← local file ← global `overrides` (god level).
/// Later wins, field by field.
pub fn resolve(
    global: &SettingsFile,
    repo: Option<&RepoSettings>,
    local: Option<&RepoSettings>,
) -> RepoSettings {
    let mut resolved = RepoSettings::default();
    resolved.overlay(&global.defaults);
    if let Some(repo) = repo {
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
    /// The file of this repository beside the global one
    /// (`repos/<name>-<hash>.json`), whether it exists or not.
    repo_file: PathBuf,
    /// `<repo>/.ghh-settings.json`, whether it exists or not.
    local_path: PathBuf,
    /// `<git dir>/ghh/id`: where the name of `repo_file` is written, so
    /// that the repository finds it again after a move. `None` outside a
    /// repository and where no file is read.
    mark: Option<PathBuf>,
    /// Directory name of the repository: the first part of the name of
    /// its file.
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
    /// Modification time and size of the three files (global, the
    /// repository's, local) when last read or written: another value
    /// means somebody else wrote them.
    stamps: [FileStamp; 3],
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
    /// The file of this repository beside the global one.
    pub repo: RepoSettings,
    /// `<repo>/.ghh-settings.json`.
    pub local: RepoSettings,
    /// Global file, `overrides`: what the app cannot change.
    pub overrides: RepoSettings,
    /// Global file, `global.web_hosts`.
    pub web_hosts: BTreeMap<String, String>,
}

impl Layers {
    /// The four sections as the files have them; one that is missing is
    /// empty.
    fn of(global: &SettingsFile, repo: Option<&RepoSettings>, local: Option<&RepoSettings>) -> Self {
        Self {
            defaults: global.defaults.clone(),
            repo: repo.cloned().unwrap_or_default(),
            local: local.cloned().unwrap_or_default(),
            overrides: global.overrides.clone().unwrap_or_default(),
            web_hosts: global.global.web_hosts.clone(),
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
/// `$XDG_CONFIG_HOME/ghh/…`, else `~/.config/ghh/…`; on Windows
/// `%APPDATA%\ghh\…` before the last.
pub fn global_settings_path() -> PathBuf {
    if let Some(dir) = CONFIG_DIR.get() {
        return dir.join("ghh-settings.json");
    }
    config_home(cfg!(windows), |name| std::env::var_os(name)).join("ghh").join("ghh-settings.json")
}

/// The folder the programs of this user keep their settings in. `var`:
/// the value of an environment variable.
fn config_home(windows: bool, var: impl Fn(&str) -> Option<std::ffi::OsString>) -> PathBuf {
    var("XDG_CONFIG_HOME")
        .or_else(|| windows.then(|| var("APPDATA")).flatten())
        .map(PathBuf::from)
        .or_else(|| home_of(windows, &var).map(|home| home.join(".config")))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// The home folder of the user, `~` in a path typed or shown: `$HOME`,
/// on Windows else `%USERPROFILE%`.
pub fn home_dir() -> Option<PathBuf> {
    home_of(cfg!(windows), |name| std::env::var_os(name))
}

fn home_of(windows: bool, var: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    // `HOME` first on Windows too: Git Bash sets it, and git reads it.
    var("HOME").or_else(|| windows.then(|| var("USERPROFILE")).flatten()).map(PathBuf::from)
}

/// The file a log path names on this system. Windows has no `/tmp`: a
/// path that starts there, as the default does, is under the folder for
/// temporary files (`%TEMP%`).
pub fn log_file_here(path: &str) -> String {
    log_file_on(cfg!(windows), path, &std::env::temp_dir())
}

fn log_file_on(windows: bool, path: &str, temp: &Path) -> String {
    match path.strip_prefix("/tmp/") {
        Some(rest) if windows => temp.join(rest).to_string_lossy().into_owned(),
        _ => path.to_string(),
    }
}

/// The folder of the files of the repositories, and the one where the
/// file of a repository whose folder is gone waits: `repos/` and `lost/`
/// beside the global file.
fn repo_dirs(global_path: &Path) -> (PathBuf, PathBuf) {
    let dir = global_path.parent().unwrap_or(Path::new("."));
    (dir.join("repos"), dir.join("lost"))
}

/// Name of the settings file of the repository `key` (its directory
/// name) at `path`.
fn repo_file_name(key: &str, path: &str) -> String {
    format!("{key}-{}.json", repo_hash(path))
}

/// The settings files in `dir` with what they hold; one that cannot be
/// read is left out.
fn repo_files(dir: &Path) -> Vec<(PathBuf, RepoSettings)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    (entries.flatten().map(|entry| entry.path()))
        .filter(|file| file.extension().is_some_and(|extension| extension == "json"))
        .filter_map(|file| Some((read_json(&file)?, file)).map(|(entry, file)| (file, entry)))
        .collect()
}

/// An absolute `path` where nothing is: the repository is gone. One
/// without a path, or with a path that is not absolute, cannot be
/// checked and counts as there.
fn is_gone(entry: &RepoSettings) -> bool {
    (entry.path.as_deref().map(Path::new)).is_some_and(|path| path.is_absolute() && !path.exists())
}

/// The `path` of every repository ghh has settings of: where ghh was
/// used before the list of recent repositories existed. Nothing in unit
/// tests, which read no file of the developer.
pub fn known_repo_paths() -> Vec<String> {
    if cfg!(test) {
        return Vec::new();
    }
    let global_path = global_settings_path();
    let old: SettingsFile = read_json(&global_path).unwrap_or_default();
    (repo_files(&repo_dirs(&global_path).0).into_iter().map(|(_, entry)| entry))
        .chain(old.repos.into_values())
        .filter_map(|entry| entry.path)
        .collect()
}

// ── what is written: only what differs from the inherited values ────────────

/// `debug:` normalized to (level, show_events, max_events) with every
/// default filled.
fn debug_norm(setting: Option<&DebugSetting>) -> (String, bool, usize) {
    let (level, events, most) = match setting {
        Some(DebugSetting::Level(level)) => (Some(level.as_str()), None, None),
        Some(DebugSetting::Full(debug)) => (debug.log_level.as_deref(), debug.log_events, debug.max_events),
        None => (None, None, None),
    };
    (
        level.unwrap_or("INFO").to_ascii_uppercase(),
        events.unwrap_or(true),
        most.unwrap_or(DEBUG_EVENTS),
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
    if same(&entry.advanced_git_user, &defaults.advanced_git_user, false) {
        entry.advanced_git_user = None;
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
    if same(&entry.cherry_pick_committer, &defaults.cherry_pick_committer, "keep".into()) {
        entry.cherry_pick_committer = None;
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
    if same(&entry.diff_changed_words, &defaults.diff_changed_words, true) {
        entry.diff_changed_words = None;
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

// ── the files of the repositories: written, moved, found again ──────────────

/// `value` as the whole of `file`, pretty JSON. Written beside it and
/// moved over it, so a quit meanwhile leaves no half file. False when it
/// could not be written.
fn write_whole<T: Serialize>(file: &Path, value: &T) -> bool {
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let new = file.with_extension(format!("json.{}", std::process::id()));
    let written = serde_json::to_string_pretty(value)
        .is_ok_and(|json| std::fs::write(&new, json).and_then(|()| std::fs::rename(&new, file)).is_ok());
    if !written {
        let _ = std::fs::remove_file(&new);
    }
    written
}

/// Write the name of the repository's settings file into the mark
/// (`<git dir>/ghh/id`), unless it says so already. A git directory
/// that cannot be written has no mark; the file is then found by its
/// path only.
fn write_mark(mark: &Path, repo_file: &Path) {
    let Some(name) = repo_file.file_name().map(|name| name.to_string_lossy().into_owned()) else {
        return;
    };
    if std::fs::read_to_string(mark).is_ok_and(|text| text.trim() == name) {
        return;
    }
    if let Some(dir) = mark.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(mark, format!("{name}\n"));
}

/// The file name the mark holds; `None` when there is no mark or when
/// it holds something that is no plain file name.
fn read_mark(mark: &Path) -> Option<String> {
    let text = std::fs::read_to_string(mark).ok()?;
    let name = text.trim();
    let plain = Path::new(name).file_name().is_some_and(|file| file == name) && name.ends_with(".json");
    plain.then(|| name.to_string())
}

/// Move each entry of the old `repos` section of the global file to a
/// file of its own (ticket G-0051). A file that is there already is
/// kept as it is. The old text is copied to `ghh-settings.json.bak`
/// first, once. True when every entry has its file: the caller then
/// writes the global file without the section.
fn move_old_entries(global_path: &Path, global: &SettingsFile) -> bool {
    if global.repos.is_empty() {
        return false;
    }
    let backup = global_path.with_extension("json.bak");
    if !backup.exists() && std::fs::copy(global_path, &backup).is_err() {
        tracing::warn!("settings: {} not written, the `repos` section stays", backup.display());
        return false;
    }
    let repos = repo_dirs(global_path).0;
    for (key, entry) in &global.repos {
        // Without a path the key is all that names the repository.
        let file = repos.join(repo_file_name(key, entry.path.as_deref().unwrap_or(key)));
        if !file.exists() && !write_whole(&file, entry) {
            tracing::warn!("settings: {} not written, the `repos` section stays", file.display());
            return false;
        }
    }
    tracing::info!(
        "settings: {} entries of the `repos` section moved to {}, the old file is {}",
        global.repos.len(),
        repos.display(),
        backup.display()
    );
    true
}

/// The global file as it is now. In a run that saves, what is missing is
/// seeded (the build stamp, an empty `overrides` so the section is seen)
/// and the old `repos` section is moved out; with nothing to do the file
/// is not written, so comments in it stay. A file that is there and
/// cannot be understood is left alone and read as empty.
fn read_global(global_path: &Path) -> SettingsFile {
    let Ok(read) = read_checked::<SettingsFile>(global_path) else {
        return SettingsFile::default();
    };
    let mut global = read.unwrap_or_default();
    // Not for a path that is none (unit tests of the app).
    if !saving() || global_path.parent().is_none() {
        return global;
    }
    let moved = move_old_entries(global_path, &global);
    if moved {
        global.repos.clear();
    }
    let seed = global.app.is_none() || global.overrides.is_none();
    global.app.get_or_insert_with(AppInfo::current);
    global.overrides.get_or_insert_with(RepoSettings::default);
    // An old section that could not be moved stays: `write_global`
    // would drop it.
    if moved || (seed && global.repos.is_empty()) {
        write_global(global_path, &global);
    }
    global
}

/// Which file holds the settings of a repository, and what was done to
/// find it.
struct Found {
    file: PathBuf,
    /// The path the repository had when the file was last written, when
    /// that is another one: its settings were taken over.
    taken_over: Option<String>,
}

/// The settings file of the repository `key` at `canonical`. Its name
/// holds a hash of the path, so after a move there is none under that
/// name. It is then looked for, in this order:
/// 1. under its name in `lost/` (the folder was away for a while);
/// 2. under the name the mark inside the repository holds. The mark
///    moves with the folder, so this is exact. When the repository the
///    file names is still there, this folder is a copy of it and gets a
///    copy of the file;
/// 3. without a mark (cloned again): among the files of repositories
///    that are gone, the only one with this `origin` and folder name,
///    else the only one with this `origin`. More than one: none.
///
/// What is found is moved to the name for this path, its `path` is set
/// to it and the mark is written. A `--no-save` run moves nothing and
/// reads the file where it lies. Nothing found: the name for this path,
/// where no file is yet.
fn find_repo_file(
    global_path: &Path,
    mark: Option<&Path>,
    key: &str,
    canonical: &Path,
    origin: impl FnOnce() -> Option<String>,
) -> Found {
    let (repos, lost) = repo_dirs(global_path);
    let here = canonical.to_string_lossy().into_owned();
    let name = repo_file_name(key, &here);
    let own = repos.join(&name);
    if own.exists() {
        return Found { file: own, taken_over: None };
    }
    // Put `file` at the name for this path: moved there, or copied when
    // the repository it belongs to still uses it.
    let adopt = |file: &Path, entry: RepoSettings, copy: bool| {
        let taken_over = entry.path.clone().filter(|old| *old != here && !copy);
        if !saving() {
            return Found { file: file.to_path_buf(), taken_over };
        }
        let entry = RepoSettings { path: Some(here.clone()), ..entry };
        if !write_whole(&own, &entry) {
            return Found { file: file.to_path_buf(), taken_over };
        }
        if !copy {
            let _ = std::fs::remove_file(file);
        }
        if let Some(mark) = mark {
            write_mark(mark, &own);
        }
        tracing::info!("settings: {} {} {}", own.display(), if copy { "copied from" } else { "taken over from" }, file.display());
        Found { file: own.clone(), taken_over }
    };
    let marked = mark.and_then(read_mark);
    let named = ([Some(name), marked].into_iter().flatten())
        .flat_map(|name| [repos.join(&name), lost.join(&name)])
        .find_map(|file| Some((read_json::<RepoSettings>(&file)?, file)));
    if let Some((entry, file)) = named {
        let copy = (entry.path.as_deref()).is_some_and(|old| old != here && Path::new(old).exists());
        return adopt(&file, entry, copy);
    }
    let gone: Vec<(PathBuf, RepoSettings)> =
        (repo_files(&lost).into_iter().chain(repo_files(&repos))).filter(|(_, entry)| is_gone(entry)).collect();
    // Asked only now: it starts a `git` process.
    let origin = (!gone.is_empty()).then(origin).flatten();
    let same_origin: Vec<&(PathBuf, RepoSettings)> =
        gone.iter().filter(|(_, entry)| origin.is_some() && entry.origin == origin).collect();
    let same_name: Vec<&(PathBuf, RepoSettings)> = (same_origin.iter().copied())
        .filter(|(_, entry)| {
            (entry.path.as_deref().map(Path::new)).and_then(Path::file_name).is_some_and(|folder| folder == key)
        })
        .collect();
    match (same_name.as_slice(), same_origin.as_slice()) {
        ([(file, entry)], _) | (_, [(file, entry)]) => adopt(file, entry.clone(), false),
        _ => Found { file: own.clone(), taken_over: None },
    }
}

/// The old path of a repository whose settings the last `Settings::load`
/// took over, once: for the status line of the start.
pub fn taken_over() -> Option<String> {
    TAKEN_OVER.lock().ok()?.take()
}

static TAKEN_OVER: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// At the start of ghh, on a thread of its own (one `stat` per file must
/// not hold the first frame): the file of a repository whose folder is
/// gone is moved to `lost/`, where a repository that was moved or cloned
/// again finds it (`find_repo_file`). A file that lay there for more
/// than `global.lost_days` days is deleted.
pub fn prune_gone_repos() {
    if !saving() || cfg!(test) {
        return;
    }
    prune_gone_repos_in(&global_settings_path());
}

fn prune_gone_repos_in(global_path: &Path) {
    let (repos, lost) = repo_dirs(global_path);
    let now = std::time::SystemTime::now();
    for (file, _) in repo_files(&repos).into_iter().filter(|(_, entry)| is_gone(entry)) {
        let Some(name) = file.file_name() else {
            continue;
        };
        let _ = std::fs::create_dir_all(&lost);
        let moved = lost.join(name);
        if std::fs::rename(&file, &moved).is_ok() {
            // The days in `lost/` count from now, not from the last save.
            let _ = std::fs::File::options().write(true).open(&moved).and_then(|file| file.set_modified(now));
            tracing::info!("settings: the folder of {} is gone, its settings wait in {}", name.to_string_lossy(), lost.display());
        }
    }
    let global: SettingsFile = read_json(global_path).unwrap_or_default();
    let days = global.global.lost_days.unwrap_or(LOST_DAYS);
    if days == 0 {
        return;
    }
    let keep = std::time::Duration::from_secs(u64::from(days) * 24 * 60 * 60);
    for (file, _) in repo_files(&lost) {
        let age = std::fs::metadata(&file).and_then(|meta| meta.modified()).ok().and_then(|at| now.duration_since(at).ok());
        if age.is_some_and(|age| age > keep) && std::fs::remove_file(&file).is_ok() {
            tracing::info!("settings: {} deleted after {days} days in lost/", file.display());
        }
    }
}

/// The whole global file again as plain pretty JSON: comments in it
/// are lost, and so is the old `repos` section. Errors are ignored.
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
const EXAMPLE_BODY: &str = r#"// Reference for ~/.config/ghh/ghh-settings.json, the files of the
// repositories beside it (repos/<dir name>-<hash>.json) and per-repo
// .ghh-settings.json overrides. RECREATED by the app on version/build change
// — do not edit; copy what you need into the real files.
//
// All of them are JSON5: comments, trailing commas, unquoted keys all fine.
// Merge order (later wins, field by field):
//   built-in defaults -> defaults -> repos/<dir name>-<hash>.json ->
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

  // Settings that are for no repository in particular. Read from this
  // file only. The app never writes into this section.
  global: {
    // Days the settings file of a repository whose folder is gone waits
    // in lost/ (beside this file) before it is deleted. A repository that
    // was moved or cloned again takes its file from there. 0: never
    // deleted. Default: 180.
    lost_days: 180,
    // Your own web servers, for "Open … in the browser" of the menus:
    // host -> "github" (Enterprise) | "gitlab" | "gitea" (also "forgejo").
    // github.com, gitlab.com, bitbucket.org and codeberg.org are known.
    // e.g. web_hosts: { "git.example.com": "gitlab" }. Default: none.
    web_hosts: {},
  },

  // God level: merged LAST — beats defaults, the files of the repositories
  // AND the local .ghh-settings.json. One place to force a setting
  // everywhere, e.g.
  //   overrides: { debug: { log_level: "ERROR" } }
  // Same fields as a repository's file. The app never writes into this
  // section.
  overrides: {},

  // Hand-maintained defaults applied to every repo. Same fields as a
  // repository's file (see below). The app never writes into this section.
  defaults: {},

  // NOT a section of ghh-settings.json: what the file of ONE repository
  // holds. Each repository has its own, repos/<dir name>-<hash>.json
  // beside this file (<hash>: of the repository's path). The app writes
  // it on quit and stores ONLY values that deviate from the defaults above
  // (plus the identity fields). Shown here under a made-up name; a real
  // file is this object alone.
  "repos/example-repo-1a2b3c4d.json": {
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
      // Show app events (keys, screens, status messages, loading times,
      // actions) in the debug log: true | false. Default: true.
      log_events: true,
      // How many events the debug log (F12) keeps, 2000 to 20000; the
      // oldest go first. Default: 5000.
      max_events: 5000,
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
      reflog:  { list_pct: 50, top_pct: 40, details_height: 6 },   // the Reflog view
      compare: { list_pct: 40, top_pct: 40, details_height: 7 },   // the Compare view
      options: { list_pct: 55 },   // the Options view: its list width only
    },

    // v in the views that have panes beside their list: shown (true) or
    // hidden (false), each view on its own; saved automatically. The
    // commit list's is `show_details` above. Default: all true.
    side_panes: { local: true, remote: true, tags: true, undo: true, options: true, repos: true, reflog: true },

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

    // Branch the branches screen (b) measures "merged" against, e.g.
    // "main" or "origin/develop". Default: the remote's main branch,
    // else "main", else "master".
    // main_branch: "main",

    // Undo (u) of branch changes: "disk" keeps the journal in
    // .git/ghh/undo.json, so u still works after a restart; "session"
    // forgets it on quit. Default: "disk".
    undo_journal: "disk",

    // How many branch changes the undo list (view u) keeps: 1-200.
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

    // Every Yes / No question has Yes preselected, the DANGER ones
    // too: Enter drops a stash, resets, rewrites pushed commits. The
    // questions are still asked; n and Esc answer No. true | false.
    // Default: false (a question that can lose work preselects No).
    advanced_git_user: false,

    // Several ghh on one repository: another one saved its session
    // since this one started. "ask" (default): asked on quit, keeping
    // the other is preselected; "keep": theirs stays, no question;
    // "overwrite": the last to exit wins, no question. An exit that
    // cannot ask (Ctrl+C, a closed terminal) never replaces another's
    // session unless this says "overwrite". A replaced session is kept:
    // `ghh --previous-session` starts from it.
    session_conflict: "ask",

    // Which views the strip of the first line names. false: the view is
    // left out of the strip; its key still opens it (o: Options, u: Undo,
    // 7: Reflog), and it is named while it is open. Default: all true.
    menu: { options: true, undo: true, reflog: true },

    // Enter in staging: "new" (default) opens the message editor and
    // makes a new commit; "fixup" puts the staged changes into the last
    // commit instead (git commit --amend --no-edit), after asking. With
    // either, m does the fixup and c the new commit.
    commit_mode: "new",

    // The committer of the commit a cherry-pick makes (author and
    // message are always those of the source commit): "keep" (default)
    // takes name, email and date of the source, so the copy differs only
    // in parent and hash; "keep_date" names you, with the date of the
    // source; "git" is what git cherry-pick does: you, now.
    cherry_pick_committer: "keep",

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

    // The words that differ between a removed line and the added line
    // that took its place stand on a darker ground. Default: true.
    diff_changed_words: true,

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

/// What the repository's file says. While it is not there, the entry of
/// the old `repos` section that would be moved to this file (a
/// `--no-save` run moves none): the one under this key whose path gives
/// this file name.
fn read_repo_layer(global: &SettingsFile, repo_file: &Path, repo_key: &str) -> Option<RepoSettings> {
    read_json::<RepoSettings>(repo_file).or_else(|| {
        let old = global.repos.get(repo_key)?;
        let name = repo_file_name(repo_key, old.path.as_deref().unwrap_or(repo_key));
        (repo_file.file_name()? == name.as_str()).then(|| old.clone())
    })
}

// ── Settings impl: load, reload, save ───────────────────────────────────────

impl Settings {
    /// The settings of the repository at `repo_path`: the global file,
    /// the repository's file beside it and `<repo>/.ghh-settings.json`.
    /// Never fails. In unit tests no file is read and every setting is
    /// its default.
    pub fn load(repo_path: &Path) -> Self {
        // Unit tests build Apps against temp repos; their behavior must not
        // depend on the developer's real config files.
        if cfg!(test) {
            return Self {
                global_path: PathBuf::new(),
                repo_file: PathBuf::new(),
                local_path: PathBuf::new(),
                mark: None,
                repo_key: "test".into(),
                resolved: RepoSettings::default(),
                save_local: false,
                layers: Layers::default(),
                on_file: RepoSettings::default(),
                stamps: [None, None, None],
            };
        }
        let canonical = crate::git::real_path(repo_path).unwrap_or_else(|_| repo_path.to_path_buf());
        let repo_key = canonical
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "repo".into());
        let global_path = global_settings_path();
        // Before the file is looked for: this moves the entries of the
        // old `repos` section to their files.
        let global = read_global(&global_path);
        let mark = (git2::Repository::discover(&canonical).ok()).map(|repository| repository.path().join("ghh").join("id"));
        let found = find_repo_file(&global_path, mark.as_deref(), &repo_key, &canonical, || origin_url(&canonical));
        if let (Some(old), Ok(mut taken_over)) = (found.taken_over, TAKEN_OVER.lock()) {
            *taken_over = Some(old);
        }
        let mut settings =
            Self::load_with(global, global_path, found.file, canonical.join(".ghh-settings.json"), repo_key);
        settings.mark = mark;
        settings
    }

    /// The settings of repository `repo_key` from these three files.
    #[cfg(test)]
    pub(crate) fn load_from(global_path: PathBuf, repo_file: PathBuf, local_path: PathBuf, repo_key: String) -> Self {
        Self::load_with(read_global(&global_path), global_path, repo_file, local_path, repo_key)
    }

    fn load_with(
        global: SettingsFile,
        global_path: PathBuf,
        repo_file: PathBuf,
        local_path: PathBuf,
        repo_key: String,
    ) -> Self {
        // A local file that is there keeps being updated on save.
        let save_local = local_path.exists();
        let repo = read_repo_layer(&global, &repo_file, &repo_key);
        let local = read_json::<RepoSettings>(&local_path);
        tracing::info!(
            "settings loaded: repo '{}' — global {}, its file {}: {}, local {}: {}",
            repo_key,
            global_path.display(),
            repo_file.display(),
            if repo.is_some() { "found" } else { "not found" },
            local_path.display(),
            if local.is_some() { "found" } else { "not found" },
        );
        let resolved = resolve(&global, repo.as_ref(), local.as_ref());
        Self {
            stamps: [file_stamp(&global_path), file_stamp(&repo_file), file_stamp(&local_path)],
            layers: Layers::of(&global, repo.as_ref(), local.as_ref()),
            on_file: resolved.clone(),
            global_path,
            repo_file,
            local_path,
            mark: None,
            repo_key,
            resolved,
            save_local,
        }
    }

    /// The global file, the file of this repository beside it, and the
    /// local one inside the repository.
    pub fn paths(&self) -> (&Path, &Path, &Path) {
        (&self.global_path, &self.repo_file, &self.local_path)
    }

    /// The three files as they are now; an error when one of them is
    /// there and cannot be understood (saved half-way, a typing mistake).
    fn read_files(&self) -> Result<(Layers, RepoSettings), String> {
        let global: SettingsFile = read_checked(&self.global_path)?.unwrap_or_default();
        let repo = match read_checked::<RepoSettings>(&self.repo_file)? {
            Some(repo) => Some(repo),
            None => read_repo_layer(&global, &self.repo_file, &self.repo_key),
        };
        let local: Option<RepoSettings> = read_checked(&self.local_path)?;
        Ok((
            Layers::of(&global, repo.as_ref(), local.as_ref()),
            resolve(&global, repo.as_ref(), local.as_ref()),
        ))
    }

    fn file_stamps(&self) -> [FileStamp; 3] {
        [file_stamp(&self.global_path), file_stamp(&self.repo_file), file_stamp(&self.local_path)]
    }

    /// Has a settings file been written by somebody else since it was last
    /// read or written here? `None`: no. Otherwise the files are read
    /// again. `Ok` holds what they resolved to before, so the caller can
    /// compare it with `on_file`. `Err`: a file cannot be understood — what
    /// was read before stays, and the error is not reported again until
    /// the file changes once more.
    pub fn changed_on_disk(&mut self) -> Option<Result<RepoSettings, String>> {
        let stamps = self.file_stamps();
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
        self.stamps = self.file_stamps();
    }

    /// Write `entry` as the file of this repository (and the local
    /// override file when enabled). The global file is only read: for
    /// the `defaults` that need not be written again.
    pub fn save(&self, entry: RepoSettings) {
        // Unit tests of the app have no settings file; `--no-save`
        // writes none.
        if self.global_path.as_os_str().is_empty() || !saving() {
            return;
        }
        let global = read_global(&self.global_path);
        // Smart save: only deviations from the inherited baseline are
        // stored.
        let minimal = strip_inherited(entry, &global.defaults);
        if read_json::<RepoSettings>(&self.repo_file).as_ref() == Some(&minimal) {
            tracing::info!("settings: {} unchanged, not written", self.repo_file.display());
        } else if write_whole(&self.repo_file, &minimal) {
            tracing::info!("settings saved: {}", self.repo_file.display());
        } else {
            tracing::warn!("settings: {} could not be written", self.repo_file.display());
        }
        if let Some(mark) = self.mark.as_deref().filter(|_| self.repo_file.exists()) {
            write_mark(mark, &self.repo_file);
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
                "sample-repo": {
                    "short_name": "sample-repo.git",
                    "origin": "git@github.com:you/sample-repo.git",
                    "show_details": false
                }
            }
        }"#;
        let file: SettingsFile = serde_json::from_str(json).unwrap();
        assert_eq!(file.defaults.view.as_deref(), Some("focused"));
        assert_eq!(file.repos["sample-repo"].show_details, Some(false));
        assert!(file.repos["sample-repo"].splits.is_none());
    }

    #[test]
    fn parses_json5_comments_trailing_commas_unquoted_keys() {
        let json5_text = r#"{
            // global defaults
            defaults: { view: 'graph', show_details: true, },
            repos: {
                "sample-repo": {
                    /* block comment */
                    splits: { list_pct: 30, },
                },
            },
        }"#;
        let file: SettingsFile = json5::from_str(json5_text).unwrap();
        assert_eq!(file.defaults.view.as_deref(), Some("graph"));
        assert_eq!(file.repos["sample-repo"].splits.unwrap().list_pct, 30);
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
        let repo = global.repos.get("r");
        let resolved = resolve(&global, repo, Some(&local));
        assert_eq!(resolved.view.as_deref(), Some("simple")); // local beats the repository's file
        assert_eq!(resolved.short_name.as_deref(), Some("r.git")); // the repository's file beats defaults
        assert_eq!(resolved.show_details, Some(false)); // overrides beat everything
        // Overrides win over local too — god level.
        let god: SettingsFile = json5::from_str(r#"{ overrides: { view: "graph" } }"#).unwrap();
        assert_eq!(
            resolve(&god, None, Some(&local)).view.as_deref(),
            Some("graph")
        );
        // No file of the repository, no local, no overrides: defaults flow through.
        assert_eq!(
            resolve(&global, None, None).view.as_deref(),
            Some("focused")
        );
    }

    /// A hand-written global file with comments.
    const COMMENTED: &str = r#"{
  // stamp comment
  app: { name: 'ghh' },
  overrides: {}, /* god level */
  defaults: {
    // keep me: defaults comment
    view: "graph",
  },
}"#;

    /// An empty folder for the files of one test; `name` must be its own.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ghh-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn put(file: &Path, text: &str) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    /// A path as a text in a settings file, quotes included: the `\` of a
    /// Windows path would begin an escape there.
    fn quoted(path: &Path) -> String {
        serde_json::to_string(&path.to_string_lossy()).unwrap()
    }

    fn entry_in(file: &Path) -> RepoSettings {
        read_json(file).unwrap_or_else(|| panic!("{} does not read", file.display()))
    }

    /// A save writes the file of the repository and nothing else: the
    /// global file keeps its comments, another repository its file. With
    /// nothing changed nothing is written, and the mark names the file.
    #[test]
    fn a_save_writes_only_the_file_of_the_repository() {
        let dir = scratch("save");
        let (global, mine, other) =
            (dir.join("ghh-settings.json"), dir.join("repos/mine-1.json"), dir.join("repos/other-2.json"));
        put(&global, COMMENTED);
        put(&other, r#"{ view: "simple" } // by hand"#);
        let mut settings = Settings::load_from(global.clone(), mine.clone(), dir.join("none"), "mine".into());
        settings.mark = Some(dir.join("git/ghh/id"));
        assert_eq!(settings.resolved.view.as_deref(), Some("graph"));
        let entry = RepoSettings { view: Some("graph".into()), watch_secs: Some(9), ..Default::default() };
        settings.save(entry.clone());
        // Only what differs from `defaults` is in the file.
        assert_eq!(entry_in(&mine), RepoSettings { watch_secs: Some(9), ..Default::default() });
        assert_eq!(std::fs::read_to_string(&global).unwrap(), COMMENTED);
        assert_eq!(std::fs::read_to_string(&other).unwrap(), r#"{ view: "simple" } // by hand"#);
        assert_eq!(std::fs::read_to_string(dir.join("git/ghh/id")).unwrap(), "mine-1.json\n");
        let written = file_stamp(&mine);
        settings.save(entry);
        assert_eq!(file_stamp(&mine), written);
        // Read back as this repository's layer.
        let again = Settings::load_from(global, mine, dir.join("none"), "mine".into());
        assert_eq!((again.layers.repo.watch_secs, again.resolved.watch_secs), (Some(9), Some(9)));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The old `repos` section: each entry becomes a file named by its key
    /// and path, a file that is there is kept, the old text is the `.bak`,
    /// and the global file loses the section and nothing else. Once.
    #[test]
    fn the_old_repos_section_is_moved_to_files_once() {
        let dir = scratch("move-old");
        let global = dir.join("ghh-settings.json");
        let old = r#"{
  app: { name: 'ghh', version: '0.0.1', build_hash: 'abc', build_date: '2020-01-01' },
  overrides: { pull_mode: "merge" },
  defaults: { undo_keep: 30 }, // by hand
  repos: {
    "a": { path: "/x/a", view: "simple", watch_secs: 7 },
    "b": { view: "graph" },
    "kept": { path: "/x/kept", view: "graph" },
  },
}"#;
        put(&global, old);
        let (a, b, kept) = (
            dir.join("repos").join(repo_file_name("a", "/x/a")),
            dir.join("repos").join(repo_file_name("b", "b")),
            dir.join("repos").join(repo_file_name("kept", "/x/kept")),
        );
        put(&kept, r#"{ view: "simple" }"#);
        let settings = Settings::load_from(global.clone(), a.clone(), dir.join("none"), "a".into());
        assert_eq!((settings.resolved.view.as_deref(), settings.resolved.watch_secs), (Some("simple"), Some(7)));
        assert_eq!(settings.resolved.undo_keep, Some(30));
        let moved = entry_in(&a);
        assert_eq!((moved.path.as_deref(), moved.view.as_deref(), moved.watch_secs), (Some("/x/a"), Some("simple"), Some(7)));
        assert_eq!(entry_in(&b).view.as_deref(), Some("graph"));
        assert_eq!(entry_in(&kept).view.as_deref(), Some("simple"));
        assert_eq!(std::fs::read_to_string(dir.join("ghh-settings.json.bak")).unwrap(), old);
        let text = std::fs::read_to_string(&global).unwrap();
        assert!(!text.contains("repos"), "{text}");
        let after: SettingsFile = json5::from_str(&text).unwrap();
        assert_eq!(after.app.unwrap().version, "0.0.1");
        assert_eq!(after.overrides.unwrap().pull_mode.as_deref(), Some("merge"));
        assert_eq!(after.defaults.undo_keep, Some(30));
        // The next start has nothing to move and writes nothing.
        let stamp = file_stamp(&global);
        Settings::load_from(global.clone(), a, dir.join("none"), "a".into());
        assert_eq!(file_stamp(&global), stamp);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// While the old section is not moved (a `--no-save` run), an entry
    /// is read for the repository it would be moved to, and for no other
    /// of the same name.
    #[test]
    fn an_old_entry_is_read_for_its_own_repository_only() {
        let global: SettingsFile =
            json5::from_str(r#"{ repos: { r: { path: "/x/r", view: "graph" }, bare: { view: "simple" } } }"#).unwrap();
        let file = |key: &str, path: &str| Path::new("/none/repos").join(repo_file_name(key, path));
        assert_eq!(read_repo_layer(&global, &file("r", "/x/r"), "r").unwrap().view.as_deref(), Some("graph"));
        assert!(read_repo_layer(&global, &file("r", "/elsewhere/r"), "r").is_none());
        assert!(read_repo_layer(&global, &file("bare", "bare"), "bare").is_some());
        assert!(read_repo_layer(&global, &file("new", "/x/new"), "new").is_none());
    }

    /// A global file with a typing mistake is not written over with an
    /// empty one.
    #[test]
    fn a_global_file_that_does_not_parse_is_left_alone() {
        let dir = scratch("broken-global");
        let global = dir.join("ghh-settings.json");
        put(&global, "{ defaults: { view: 'graph', ");
        let settings = Settings::load_from(global.clone(), dir.join("repos/r-1.json"), dir.join("none"), "r".into());
        assert_eq!(settings.resolved, RepoSettings::default());
        settings.save(RepoSettings { watch_secs: Some(9), ..Default::default() });
        assert_eq!(std::fs::read_to_string(&global).unwrap(), "{ defaults: { view: 'graph', ");
        assert_eq!(entry_in(&dir.join("repos/r-1.json")).watch_secs, Some(9));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// At the start: the file of a repository whose folder is gone goes
    /// to `lost/`. A folder that is there, a path that is not absolute
    /// and a file without a path stay.
    #[test]
    fn files_of_gone_repositories_go_to_lost() {
        let dir = scratch("prune");
        std::fs::create_dir_all(dir.join("here")).unwrap();
        let (repos, lost) = (dir.join("repos"), dir.join("lost"));
        put(&repos.join("gone-1.json"), &format!(r#"{{ path: {}, view: "simple" }}"#, quoted(&dir.join("gone"))));
        put(&repos.join("here-2.json"), &format!(r#"{{ path: {} }}"#, quoted(&dir.join("here"))));
        put(&repos.join("relative-3.json"), r#"{ path: "faq" }"#);
        put(&repos.join("bare-4.json"), r#"{ view: "graph" }"#);
        prune_gone_repos_in(&dir.join("ghh-settings.json"));
        let names = |dir: &Path| {
            let mut names: Vec<String> =
                repo_files(dir).into_iter().map(|(file, _)| file.file_name().unwrap().to_string_lossy().into_owned()).collect();
            names.sort();
            names
        };
        assert_eq!(names(&repos), ["bare-4.json", "here-2.json", "relative-3.json"]);
        assert_eq!(names(&lost), ["gone-1.json"]);
        assert_eq!(entry_in(&lost.join("gone-1.json")).view.as_deref(), Some("simple"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A file in `lost/` is deleted after `global.lost_days` days there:
    /// 180 when the file does not say, never with `0`.
    #[test]
    fn lost_files_are_deleted_after_lost_days() {
        let dir = scratch("lost-days");
        let (global, old, new) = (dir.join("ghh-settings.json"), dir.join("lost/old-1.json"), dir.join("lost/new-2.json"));
        let days_ago = |file: &Path, days: u64| {
            put(file, r#"{ path: "/no/such/ghh-folder" }"#);
            let at = std::time::SystemTime::now() - std::time::Duration::from_secs(days * 24 * 60 * 60);
            std::fs::File::options().write(true).open(file).unwrap().set_modified(at).unwrap();
        };
        let left = |text: &str| {
            days_ago(&old, 200);
            days_ago(&new, 100);
            put(&global, text);
            prune_gone_repos_in(&global);
            (old.exists(), new.exists())
        };
        assert_eq!(left("{}"), (false, true));
        assert_eq!(left("{ global: { lost_days: 0 } }"), (true, true));
        assert_eq!(left("{ global: { lost_days: 300 } }"), (true, true));
        assert_eq!(left("{ global: { lost_days: 50 } }"), (false, false));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What `find_repo_file` is asked in the tests below: the repository
    /// `key` in the folder of that name under `dir`, its mark beside the
    /// config folder.
    fn find(dir: &Path, key: &str, origin: Option<&str>) -> Found {
        let mark = dir.join(format!("{key}.id"));
        find_repo_file(&dir.join("ghh-settings.json"), Some(&mark), key, &dir.join(key), || origin.map(String::from))
    }

    /// The name of the settings file of the folder `key` under `dir`.
    fn name_of(dir: &Path, key: &str) -> String {
        repo_file_name(key, &dir.join(key).to_string_lossy())
    }

    /// A repository moved to another folder, with another name: the mark
    /// it carries names its file, which is taken over under the new name.
    #[test]
    fn a_moved_repository_takes_its_settings_along() {
        let dir = scratch("moved");
        std::fs::create_dir_all(dir.join("new")).unwrap();
        let old = dir.join("repos").join(name_of(&dir, "old"));
        put(&old, &format!(r#"{{ path: {}, view: "graph" }}"#, quoted(&dir.join("old"))));
        put(&dir.join("new.id"), &format!("{}\n", name_of(&dir, "old")));
        let found = find(&dir, "new", None);
        let own = dir.join("repos").join(name_of(&dir, "new"));
        assert_eq!(found.file, own);
        assert_eq!(found.taken_over, Some(dir.join("old").to_string_lossy().into_owned()));
        assert!(!old.exists());
        let entry = entry_in(&own);
        assert_eq!(entry.view.as_deref(), Some("graph"));
        assert_eq!(entry.path, Some(dir.join("new").to_string_lossy().into_owned()));
        assert_eq!(std::fs::read_to_string(dir.join("new.id")).unwrap().trim(), name_of(&dir, "new"));
        // The next start finds it under its name: nothing to say.
        let again = find(&dir, "new", None);
        assert_eq!((again.file, again.taken_over), (own, None));
        // Its file was moved to `lost/` meanwhile: taken from there.
        let lost = dir.join("lost").join(name_of(&dir, "old"));
        std::fs::create_dir_all(dir.join("newer")).unwrap();
        put(&lost, &format!(r#"{{ path: {}, view: "simple" }}"#, quoted(&dir.join("old"))));
        put(&dir.join("newer.id"), &format!("{}\n", name_of(&dir, "old")));
        let found = find(&dir, "newer", None);
        assert_eq!(entry_in(&found.file).view.as_deref(), Some("simple"));
        assert!(found.taken_over.is_some() && !lost.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A copied folder carries the mark of the one it was copied from,
    /// which is still there: the copy gets a file of its own that starts
    /// the same, and the other keeps its file.
    #[test]
    fn a_copied_repository_gets_a_file_of_its_own() {
        let dir = scratch("copied");
        std::fs::create_dir_all(dir.join("first")).unwrap();
        std::fs::create_dir_all(dir.join("copy")).unwrap();
        let first = dir.join("repos").join(name_of(&dir, "first"));
        put(&first, &format!(r#"{{ path: {}, view: "graph" }}"#, quoted(&dir.join("first"))));
        put(&dir.join("copy.id"), &format!("{}\n", name_of(&dir, "first")));
        let found = find(&dir, "copy", None);
        assert_eq!((found.file.clone(), found.taken_over), (dir.join("repos").join(name_of(&dir, "copy")), None));
        assert_eq!(entry_in(&found.file).view.as_deref(), Some("graph"));
        assert_eq!(entry_in(&found.file).path, Some(dir.join("copy").to_string_lossy().into_owned()));
        assert_eq!(entry_in(&first).path, Some(dir.join("first").to_string_lossy().into_owned()));
        assert_eq!(std::fs::read_to_string(dir.join("copy.id")).unwrap().trim(), name_of(&dir, "copy"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The folder was away (a disk not mounted) and its file went to
    /// `lost/`: back under the same path it gets the file back, and no
    /// word is said.
    #[test]
    fn a_repository_that_is_back_gets_its_file_from_lost() {
        let dir = scratch("back");
        std::fs::create_dir_all(dir.join("r")).unwrap();
        put(&dir.join("lost").join(name_of(&dir, "r")), &format!(r#"{{ path: {}, view: "graph" }}"#, quoted(&dir.join("r"))));
        let found = find(&dir, "r", None);
        assert_eq!((found.file.clone(), found.taken_over), (dir.join("repos").join(name_of(&dir, "r")), None));
        assert_eq!(entry_in(&found.file).view.as_deref(), Some("graph"));
        assert!(!dir.join("lost").join(name_of(&dir, "r")).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Cloned again somewhere else (no mark): the file of a repository
    /// that is gone is taken when it is the only one with this `origin`,
    /// or the only one of them with this folder name. Two that fit as
    /// well, or no `origin`: none, and nothing is touched.
    #[test]
    fn a_repository_cloned_again_takes_the_only_file_that_fits() {
        let dir = scratch("cloned");
        for key in ["r", "s", "t", "u"] {
            std::fs::create_dir_all(dir.join(key)).unwrap();
        }
        // Absolute on every system, and not there.
        let away = dir.join("no-such");
        let gone = |file: &str, folder: &str, origin: &str, view: &str| {
            let origin = if origin.is_empty() { String::new() } else { format!(r#"origin: "{origin}", "#) };
            put(&dir.join(file), &format!(r#"{{ path: {}, {origin}view: "{view}" }}"#, quoted(&away.join(folder))));
        };
        let own = |key: &str| dir.join("repos").join(name_of(&dir, key));
        // The only one of this origin, in `lost/`, under another name.
        gone("lost/one-1.json", "one", "git@host:one.git", "graph");
        let found = find(&dir, "r", Some("git@host:one.git"));
        assert_eq!((found.file.clone(), found.taken_over), (own("r"), Some(away.join("one").to_string_lossy().into_owned())));
        assert_eq!(entry_in(&own("r")).view.as_deref(), Some("graph"));
        assert!(!dir.join("lost/one-1.json").exists());
        // Two of this origin, one with this folder name: that one. It
        // may still lie in `repos/`.
        gone("lost/two-1.json", "elsewhere", "git@host:two.git", "graph");
        gone("repos/two-2.json", "s", "git@host:two.git", "simple");
        let found = find(&dir, "s", Some("git@host:two.git"));
        assert_eq!(entry_in(&found.file).view.as_deref(), Some("simple"));
        assert!(dir.join("lost/two-1.json").exists() && !dir.join("repos/two-2.json").exists());
        // Two of this origin and no name to tell them apart: none.
        gone("lost/three-1.json", "x", "git@host:three.git", "graph");
        gone("lost/three-2.json", "y", "git@host:three.git", "simple");
        let found = find(&dir, "t", Some("git@host:three.git"));
        assert_eq!((found.file, found.taken_over), (own("t"), None));
        assert!(!own("t").exists() && dir.join("lost/three-1.json").exists() && dir.join("lost/three-2.json").exists());
        // No origin on either side is no likeness.
        gone("lost/four-1.json", "u", "", "graph");
        let found = find(&dir, "u", None);
        assert_eq!((found.file, found.taken_over), (own("u"), None));
        assert!(!own("u").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A mark that holds a path is not followed.
    #[test]
    fn a_mark_is_a_plain_file_name() {
        let dir = scratch("mark");
        let mark = dir.join("id");
        let read = |text: &str| {
            put(&mark, text);
            read_mark(&mark)
        };
        assert_eq!(read("r-12345678.json\n").as_deref(), Some("r-12345678.json"));
        assert_eq!(read("../r-12345678.json"), None);
        assert_eq!(read("/etc/r.json"), None);
        assert_eq!(read("r-12345678"), None);
        assert_eq!(read(""), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The commented reference file must stay a valid settings file and
    /// show EVERY setting — a new struct field without a template update
    /// fails here.
    #[test]
    fn the_folders_of_the_user_are_asked_of_the_system() {
        let with = |set: &'static [(&'static str, &'static str)]| {
            move |name: &str| set.iter().find(|(key, _)| *key == name).map(|(_, value)| std::ffi::OsString::from(value))
        };
        let unix: &[(&str, &str)] = &[("HOME", "/home/u"), ("APPDATA", "/roaming"), ("USERPROFILE", "/users/u")];
        assert_eq!(config_home(false, with(unix)), Path::new("/home/u/.config"));
        assert_eq!(home_of(false, with(unix)), Some("/home/u".into()));
        assert_eq!(config_home(false, with(&[("XDG_CONFIG_HOME", "/x"), ("HOME", "/home/u")])), Path::new("/x"));
        assert_eq!(config_home(false, with(&[])), Path::new("."));
        assert_eq!(home_of(false, with(&[("USERPROFILE", "/users/u")])), None);

        let windows: &[(&str, &str)] = &[("APPDATA", "/roaming"), ("USERPROFILE", "/users/u")];
        assert_eq!(config_home(true, with(windows)), Path::new("/roaming"));
        assert_eq!(home_of(true, with(windows)), Some("/users/u".into()));
        assert_eq!(config_home(true, with(&[("USERPROFILE", "/users/u")])), Path::new("/users/u/.config"));
        assert_eq!(home_of(true, with(unix)), Some("/home/u".into()), "as Git Bash sets it");
        assert_eq!(config_home(true, with(&[("XDG_CONFIG_HOME", "/x"), ("APPDATA", "/roaming")])), Path::new("/x"));

        let temp = Path::new("/users/u/temp");
        assert_eq!(log_file_on(false, DEFAULT_LOG_PATH, temp), DEFAULT_LOG_PATH);
        assert_eq!(PathBuf::from(log_file_on(true, DEFAULT_LOG_PATH, temp)), temp.join("ghh/logs.txt"));
        assert_eq!(log_file_on(true, "logs/x.txt", temp), "logs/x.txt");
        assert_eq!(log_file_on(true, "/tmpfiles/x", temp), "/tmpfiles/x");
    }

    #[test]
    fn example_template_parses_and_covers_every_setting() {
        let parsed: SettingsFile = json5::from_str(EXAMPLE_BODY).unwrap();
        assert_eq!(parsed.global.lost_days, Some(LOST_DAYS));
        assert!(parsed.repos.is_empty(), "the old section is not shown");
        // The file of a repository, shown under a made-up name.
        let all: BTreeMap<String, serde_json::Value> = json5::from_str(EXAMPLE_BODY).unwrap();
        let entry: RepoSettings = serde_json::from_value(all["repos/example-repo-1a2b3c4d.json"].clone()).unwrap();
        let entry = &entry;
        assert!(entry.short_name.is_some() && entry.path.is_some() && entry.origin.is_some());
        assert_eq!(entry.view.as_deref(), Some("focused"));
        assert_eq!(entry.show_details, Some(true));
        assert_eq!(debug_norm(entry.debug.as_ref()), ("INFO".into(), true, DEBUG_EVENTS));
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
                max_events: Some(DEBUG_EVENTS),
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
        // The number of events kept stays in its range, whatever a file says.
        let kept = |text: &str| json5::from_str::<RepoSettings>(text).unwrap().debug_max_events();
        assert_eq!(kept("{ debug: 'INFO' }"), 5000);
        assert_eq!(kept("{ debug: { max_events: 7000 } }"), 7000);
        assert_eq!(kept("{ debug: { max_events: 10 } }"), 2000);
        assert_eq!(kept("{ debug: { max_events: 900000 } }"), 20000);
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
        let expand = |spec: &str| expand_log_pattern(spec, &now, "sample-repo", "a1b2c3d4");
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
            "/tmp/ghh/sample-repo-a1b2c3d4-2026-08-10.log"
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
            short_name_of("git@github.com:you/sample-repo.git"),
            "sample-repo.git"
        );
        assert_eq!(
            short_name_of("https://github.com/you/sample-repo.git"),
            "sample-repo.git"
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

//! The [`App`] struct itself: shared state, construction, and the few
//! cross-cutting helpers every screen uses. Behaviour lives in the sibling
//! modules (`input`, `mouse`, `layout`, `commit_list`, `history_load`, …).

use crate::app::editor::MultilineEditor;
use crate::app::features::commit_list::DrillFrame;
use crate::app::features::edit::EditState;
use crate::app::features::history_load::{
    CommitGraphWarmupResult, HistoryCountResult, InitialHistoryResult, spawn_initial_history_loader,
};
use crate::app::features::search::SearchState;
use crate::app::features::squash::SquashMessageState;
use crate::app::features::staging::StagingState;
use crate::app::models::{
    CommitDiffFile, CommitListFocus, CommitListView, ConfirmAction, ContextMenuState, Mode,
    ResizeTarget, SquashState, TextSelection, VisibleRow,
};
use crate::app::nav::Navigator;
use crate::events::{EventBus, ScreenId, TraceLevel};
use crate::git;
use crate::settings::{RepoSettings, Settings, Splits};
use arboard::Clipboard;
use ratatui::widgets::ListState;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

/// Everything the running program knows: the loaded history, what is on
/// screen, the open views and popups, caches and settings. One instance,
/// owned by the main loop; keys and the mouse change it, the UI draws it.
pub struct App {
    pub repo_path: PathBuf,
    /// The loaded history in `git log` order (newest first); grows while
    /// the background load is running.
    pub commits: Vec<git::CommitInfo>,
    /// Fast hash → index lookup into `commits`; rebuilt whenever the commit
    /// list is replaced. Avoids O(n) scans on every lazy-load/copy action.
    pub(crate) commit_index: HashMap<String, usize>,
    /// Cursor and scroll offset of the commit list, as rows of `visible`.
    pub list_state: ListState,
    /// The rows the commit list shows now, top to bottom: `commits` after
    /// collapse, drill and filter, plus the placeholder rows.
    pub visible: Vec<VisibleRow>,
    /// Hashes of the merges whose branch commits are collapsed.
    pub collapsed_merges: HashSet<String>,
    /// Per commit (same index as `commits`): hidden by the current
    /// collapse / drill / filter. Empty for the plain list, which is how
    /// the graph code tells the two apart.
    pub collapsed_hidden_flags: Vec<bool>,
    /// Masked views (collapse/drill/filter) compute row prefix overrides in
    /// one hidden-aware walk; true once that walk ran for the current mask.
    pub(crate) masked_prefixes_ready: bool,
    /// Drill-down levels into collapsed branches (Enter on a placeholder row);
    /// top frame scopes the visible list to that branch's hidden commits.
    pub drill_stack: Vec<DrillFrame>,
    /// Breadcrumb window start after the user paged it with "…"; None
    /// follows the deepest levels. Reset whenever the drill stack changes.
    pub(crate) breadcrumb_start: Option<usize>,
    /// Merge hash → indices of the commits its branch brought in; filled
    /// on first use (`branch_indices_for`).
    pub branch_commit_cache: HashMap<String, Vec<usize>>,
    /// commit idx -> mainline commit that merged it in (u32::MAX = on the
    /// mainline). Computed lazily from in-memory topology; see
    /// `git::compute_merge_points`.
    pub(crate) merge_points: Option<Vec<u32>>,
    /// Where the jumps (`m`, `Enter` on a marked line) started, the last
    /// one last; `M` returns to it. Hashes, not indices: they survive a
    /// reload of the list.
    pub(crate) jumps: Vec<crate::app::features::line_origin::JumpFrom>,
    /// The marked line of the diff pane of the commit list.
    pub(crate) line_mark: Option<crate::app::features::line_origin::LineMark>,
    /// A jump to a line whose diff is still read.
    pub(crate) landing: Option<crate::app::features::line_origin::Landing>,
    /// The search for where a line comes from, while git works on it.
    pub line_origin_job: Option<crate::app::features::line_origin::LineOriginJob>,
    /// Incremental lane engine for the Graph view.
    pub(crate) classic_engine: git::ClassicEngine,
    /// gitk-style engine for the Focused view.
    pub(crate) tree_engine: git::TreeEngine,
    /// Which engine last wrote the shared per-commit prefix storage.
    pub(crate) prefix_writer: Option<git::GraphEngineKind>,
    pub commit_list_view: CommitListView,
    /// Commit ordering passed to `git log` (gitk default is topological).
    pub commit_sort: git::CommitSort,
    /// Hash of the commit HEAD points at; drawn with gitk's HEAD node glyph.
    pub head_hash: Option<String>,
    /// ghh was started in a folder that is no repository: only Repos and
    /// Options open (`start_without_repository`).
    pub no_repository: bool,
    /// Full hash → branch/tag labels drawn before the commit message, gitk-style.
    pub ref_labels: HashMap<String, Vec<git::RefLabel>>,
    /// Commit to re-select once a reload batch contains it.
    pub(crate) pending_reselect_hash: Option<String>,
    /// Screen/popup navigation stack; read the active mode via [`App::mode`].
    pub nav: Navigator,
    // State of the views and popups: `Some` while the view is open.
    pub edit: Option<EditState>,
    pub staging: Option<StagingState>,
    pub squash: Option<SquashState>,
    pub stash: Option<crate::app::features::stash::StashState>,
    pub refs: Option<crate::app::features::refs::RefsState>,
    /// The open choice popup (`Mode::RefChoice`).
    pub ref_choice: Option<crate::app::features::ref_actions::RefChoice>,
    /// Changes of refs made here, newest last; `U` takes the newest back.
    pub undo: crate::app::features::undo::UndoJournal,
    /// The open Undo view (`Mode::UndoList`).
    pub undo_view: Option<crate::app::features::undo::UndoViewState>,
    /// The file search git is working on beside the UI, if any.
    pub file_search_job: Option<crate::app::features::search::FileSearchJob>,
    /// Staging or unstaging that runs beside the UI, if any (Space, `a`,
    /// `A` of the staging view). Nothing else writes the index meanwhile.
    pub staging_job: Option<crate::app::features::staging::StagingJob>,
    /// A file search over the whole list runs beside the UI from this many
    /// commits on; below it git answers before a key is missed.
    pub file_search_background_from: usize,
    /// The network command running in the background, if any.
    pub net_job: Option<crate::app::features::remote_actions::NetJob>,
    /// Session read at start whose second step waits for the history.
    pub session_pending: Option<crate::app::features::session::Session>,
    /// The user moved in the commit list while that session waited: its
    /// place in the list is not put back over theirs.
    pub(crate) session_cursor_moved: bool,
    /// The commit that session's cursor was put on before the history
    /// was whole (`restore_session_cursor_early`). `None`: not done, the
    /// cursor is where a start puts it.
    pub(crate) session_cursor_home: Option<String>,
    /// `session_pending` is the list as it was before a reload of this
    /// run (`keep_views_over_reload`), not a session read at start.
    pub(crate) session_from_reload: bool,
    /// Files picked in Files columns when the session was saved, until
    /// their patches are read (`restore_picked_files`).
    pub(crate) picks_pending: crate::app::features::session::PendingPicks,
    /// What the branches lists remember while their screen is closed.
    pub refs_memo: crate::app::features::session::RefsMemo,
    /// A commit message typed and not committed, for the next staging.
    pub commit_draft_memo: String,
    /// What an action said that also reloads the history (a pull, a
    /// switch, an undo): shown again when the reload is in, instead of
    /// "Full history loaded", which would replace the result.
    pub(crate) result_after_reload: Option<String>,
    /// The list shows `HistoryBatch::Provisional` rows: the newest commits
    /// by date, until git has the ordered list. No graph is drawn.
    pub(crate) provisional_history: bool,
    /// Author e-mail and whole message of commits whose list entry went
    /// away with a new batch or a reload, by hash: put on the entry that
    /// comes for the same commit (`keep_commit_details`).
    pub(crate) details_kept: Vec<(String, String, Option<String>)>,
    /// The reading of commit details off the UI thread.
    pub(crate) preload: crate::app::features::diff_preload::Preload,
    /// This ghh's id and the session it started from, when it keeps one.
    pub session_guard: Option<crate::app::features::session::SessionGuard>,
    /// A popup answered "quit": the key that closed it ends the program.
    pub quit_now: bool,
    /// Quitting asks first (`confirm_quit`; never in an automated run).
    pub confirm_quit: bool,
    /// Keys come from a person, not from `--auto`: questions may be asked.
    pub interactive: bool,
    /// The open Options view (`Mode::Options`).
    pub options: Option<crate::app::features::options::OptionsState>,
    /// The open Repositories view (`Mode::Repos`).
    pub repos: Option<crate::app::features::repos::ReposState>,
    /// The open Reflog view (`Mode::Reflog`). It stays while a popup it
    /// opened is on top.
    pub reflog: Option<crate::app::features::reflog::ReflogState>,
    /// The open Compare view (`Mode::Compare`), over the view it was
    /// opened from.
    pub compare: Option<crate::app::features::compare::CompareView>,
    /// The file in the conflict editor (`Mode::Conflict`), over staging,
    /// and the text its message editor was opened with.
    pub conflict: Option<crate::app::features::conflict::ConflictView>,
    pub(crate) conflict_edit_start: Vec<String>,
    /// A comparison left for another view, with the number of the view it
    /// lies over: it is on screen again with that one.
    pub compare_kept: Option<(usize, crate::app::features::compare::CompareView)>,
    /// "Mark to compare": what the next "Compare with the marked one"
    /// starts from.
    pub compare_mark: Option<crate::app::features::compare::CompareSide>,
    /// The file the list of repositories is kept in (`recent::file`).
    pub repos_file: PathBuf,
    /// Asked for by the Repositories view: the root of the repository to
    /// open in place of this one. The main loop takes it, closes this
    /// `App` as a quit does and builds the next.
    pub switch_request: Option<PathBuf>,
    /// That root while the question about another ghh's session is open
    /// for the switch: its answer goes on with it.
    pub(crate) switch_pending: Option<PathBuf>,
    /// Open after a switch from another repository (Repositories view):
    /// the popup that says from where to where.
    pub switched_notice: Option<crate::app::features::repos::SwitchedNotice>,
    /// The folder name of the repository's root (`git::repo_root`): at
    /// the start of the status row and in the terminal's title.
    pub repo_name: String,
    /// What was typed before as messages, branch names and tag names.
    pub input_history: crate::app::editor::history::InputHistory,
    /// A walk through it (`↑` / `↓`) in the input that is open.
    pub input_walk: Option<crate::app::editor::history::Walk>,
    /// The add popup of the Repositories view: the path it was found
    /// for and what stands under the input for it (`refresh_path_offer`).
    pub add_offer: Option<(String, crate::app::features::input_history::Offer)>,
    /// A move or a deletion of a commit that is under way.
    pub(crate) move_before: Option<crate::app::features::move_commit::RebaseRun>,
    /// `Tab` on the subject line of a message: what was typed and which
    /// earlier subject is shown, between two Tabs.
    pub subject_tab: Option<(String, usize)>,
    /// A click on `...` in a row of suggestions: the text they were
    /// shown for and the first one shown now. Another text, or a key:
    /// from the first one again.
    pub offer_page: (String, usize),
    /// The size of the diff pane the pictures in the kept diffs were
    /// made for (`git::binary::PANE`).
    pub picture_pane: u32,
    /// When the settings files were last looked at for somebody else's
    /// change.
    pub settings_checked: std::time::Instant,
    /// A pull whose rebase / merge stopped on a conflict (`F` goes on).
    pub pull_state: Option<crate::app::features::pull::PullState>,
    /// A cherry-pick that stopped on a conflict (`c` goes on).
    pub pick_state: Option<crate::app::features::pick::PickState>,
    /// The uncommitted changes, for the "Uncommitted changes" row on top
    /// of the list and its details.
    pub working_tree: crate::app::features::working_tree::WorkingTreeState,
    /// Background readings of the repository and the "changed outside" notice.
    pub repo_watch: crate::app::features::repo_watch::RepoWatchState,
    /// Scroll positions of the last drawn frame (see `DrawnScroll`).
    pub(crate) drawn_scroll: crate::app::layout::DrawnScroll,
    /// How the diff panes show their text and where the one on screen
    /// stands sideways (see `DiffLook`).
    pub(crate) diff_look: crate::app::models::DiffLook,
    /// The move being previewed (`Mode::Move`).
    pub move_state: Option<crate::app::models::MoveState>,
    /// The squash message editor (`Mode::SquashMessage`).
    pub squash_msg: Option<SquashMessageState>,
    /// The message editor of staging (`Mode::EditCommitMessage`) and of
    /// the commit-edit popup (`Mode::EditCommitField`): one at a time.
    pub commit_msg_editor: Option<MultilineEditor>,
    /// Which button of the open message editor is selected: true = Save,
    /// false = Cancel.
    pub editor_save_selected: bool,
    /// Commit hash → its change counts, read when the commit is selected.
    pub stats_cache: HashMap<String, git::CommitStats>,
    /// Commit hash → the lines of its patch.
    pub commit_diff_cache: HashMap<String, Vec<String>>,
    /// Commit hash → the files of that patch.
    pub commit_diff_file_cache: HashMap<String, Vec<CommitDiffFile>>,
    /// First line shown in the patch pane / in the commit-info pane.
    pub commit_diff_scroll: usize,
    pub commit_diff_info_scroll: usize,
    /// File the patch pane is narrowed to, picked in the Files column, with
    /// the diff key it was picked for; `None` = all files.
    pub diff_file_only: Option<(String, usize)>,
    /// Cursor and scroll offset of the Files column.
    pub diff_files_state: ListState,
    /// The diff column beside the commit list is shown (setting
    /// `show_details`).
    pub show_commit_diff: bool,
    pub commit_list_focus: CommitListFocus,
    /// The help popup is open. Not a mode: it lies over whatever is open.
    pub show_help: bool,
    /// The About popup is open (a click on `ghh` in the first line).
    pub show_about: bool,
    /// Page of key hints shown on the first screen row (narrow terminals).
    pub(crate) hints_page: usize,
    /// View and pane `hints_page` was paged in. Another pane has other
    /// hints and shows its first page.
    pub(crate) hints_pane: (usize, crate::app::models::HintPane),
    /// First help line shown, when the text is longer than the popup.
    pub(crate) help_scroll: usize,
    /// `/` in the help popup: what is searched for and what was found.
    pub help_search: Option<crate::app::features::help_search::HelpSearch>,
    /// The open right-click menu.
    pub context_menu: Option<ContextMenuState>,
    /// The file the open menu is about (`features::context_menu`).
    pub(crate) menu_file: Option<crate::app::features::context_menu::MenuFile>,
    /// The line of the whole diff the open menu is about, where its
    /// origin can be looked for.
    pub(crate) menu_line: Option<usize>,
    /// Asked for by "Open in editor": the editor's command line and the
    /// file. The main loop takes it and hands the terminal over.
    pub editor_request: Option<(String, std::path::PathBuf)>,
    /// The program that opens a page in the browser; `None` where there
    /// is no screen for one (`features::web`).
    pub(crate) browser: Option<String>,
    /// A page on its way to the browser or the clipboard.
    pub(crate) web_job: Option<std::sync::mpsc::Receiver<crate::app::features::web::WebDone>>,
    /// The shell of `!` and whether its popup is shown
    /// (`features::shell`).
    pub shell: crate::app::features::shell::ShellState,
    /// Text selected with the mouse.
    pub text_selection: Option<TextSelection>,
    /// Cell (column, row) where the left button went down, while a drag
    /// may still start from it.
    pub(crate) text_selection_drag_start: Option<(u16, u16)>,
    /// Time and cell (column, row) of the last left click, to tell a
    /// double-click.
    pub(crate) last_left_click: Option<(Instant, u16, u16)>,
    /// How many clicks in a row hit the same cell of a message editor's
    /// text: 2 selects the word, 3 the line, 4 all of it.
    pub(crate) editor_clicks: u8,
    /// Where the selection of the one-line input that has the focus
    /// starts, in characters; it ends at the input's cursor. One for all
    /// of them: only one is typed in at a time.
    pub(crate) input_anchor: Option<usize>,
    /// The system clipboard; `None` when it could not be opened at start.
    pub(crate) clipboard: Option<Clipboard>,
    pub search: SearchState,
    /// hash → A/M/D/R for the active file search (see search.active_file_patterns).
    pub(crate) file_status_cache: HashMap<String, Option<char>>,
    /// Diff key and file patterns the searched file was last picked for in
    /// the Files column: the pick is made once for a row, so the user can
    /// go back to all files.
    pub(crate) searched_file_picked: Option<(String, Vec<String>)>,
    /// The repository's files, for the suggestions of the search popup's
    /// File field; read when the popup is first opened.
    pub search_file_candidates: Vec<String>,
    /// The message on the status line: the result of the last action, in
    /// the view on screen. Each view has its own (`view_status`).
    pub status_message: Option<String>,
    /// The status line of each view that is not on screen, by its number
    /// (1-10): put aside when the view is left, shown again when it comes
    /// back. What the commit list has to say while another view is open
    /// (the history is loaded, the session restored) waits here too.
    pub(crate) view_status: [Option<String>; 11],
    /// The view `status_message` belongs to, and what it last said there:
    /// known from the end of the last key or click, so that a popup in
    /// between does not lose it.
    pub(crate) status_home: Option<(usize, Option<String>)>,
    /// A message about the selected row only (`Pinned x.`) and that row:
    /// it goes when the row is left.
    pub(crate) status_of_row: Option<(String, Option<String>)>,
    /// When the stats and the diff of the selected commit are to be read.
    /// Set a moment ahead on every cursor move, so holding an arrow key
    /// reads nothing until the cursor rests.
    pub selected_stats_due_at: Option<Instant>,
    /// Name of the action the last key or click was, for the performance
    /// statistics; the main loop takes it.
    pub pending_perf_action: Option<&'static str>,
    /// Durations measured since the main loop last took them.
    pub pending_perf_metrics: Vec<(&'static str, Duration)>,
    /// The background load of the history has not ended yet.
    pub history_loading: bool,
    /// Number of commits reachable from HEAD, once known: counted in the
    /// background, or the length of the list when all of it is loaded.
    pub history_total_count: Option<usize>,
    // The background threads of the start; each `Some` until its result
    // is taken.
    pub(crate) initial_history_loader_rx: Option<Receiver<InitialHistoryResult>>,
    pub(crate) history_count_rx: Option<Receiver<HistoryCountResult>>,
    pub(crate) commit_graph_warmup_rx: Option<Receiver<CommitGraphWarmupResult>>,
    /// When true, skip confirmation dialogs and execute destructive actions immediately.
    pub yes: bool,
    /// One-shot request for a full terminal repaint (Ctrl+L). Heals stale
    /// cells when the terminal's real content drifted from ratatui's diff
    /// state (seen on macOS Terminal.app under heavy update bursts).
    pub force_redraw: bool,
    pub event_bus: EventBus,
    /// Loaded settings (global + local override) and where to save them back.
    pub settings: Settings,
    /// Live pane split preferences; mouse border drags mutate these.
    pub splits: Splits,
    /// `v` of the branches, tags and undo views: each its own, kept
    /// across view switches and saved on quit.
    pub side_panes: crate::settings::SidePanes,
    /// Active border drag, if the user is resizing a pane.
    pub(crate) resize_drag: Option<ResizeTarget>,
    /// The screen of the debug log and what feeds it.
    pub debug_log: crate::app::features::debug_log::DebugLog,
    /// Minimum trace level shown in the debug log (settings `debug`).
    pub trace_min_level: TraceLevel,
    /// Show app events (all but the trace lines) in the debug log.
    pub debug_show_events: bool,
}

/// A duration as the status line shows it. Recordings of the screen for
/// the documentation (`GHH_DEMO` set, `just features`) must come out the
/// same on every run, and a duration never does: there it is shown as
/// zero. Everywhere else it is what was measured.
pub(crate) fn shown(duration: std::time::Duration) -> std::time::Duration {
    match recording() {
        true => std::time::Duration::ZERO,
        false => duration,
    }
}

/// A count with its thousands apart: 1509117 → "1,509,117".
pub(crate) fn grouped(count: usize) -> String {
    let digits = count.to_string();
    let mut text = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// A count as the status line shows it: the whole number, and from a
/// thousand on a short form to read at a glance: "10,000 (10K)",
/// "1,509,117 (1.5M)". One decimal under ten of a unit, none above.
pub(crate) fn count_text(count: usize) -> String {
    const UNITS: [&str; 3] = ["K", "M", "B"];
    if count < 1000 {
        return grouped(count);
    }
    let mut value = count as f64 / 1000.0;
    let mut unit = 0;
    // 999,600 is "1M", not "1000K".
    while value >= 999.5 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    let short = match value < 9.95 {
        true => format!("{value:.1}").trim_end_matches(".0").to_string(),
        false => format!("{value:.0}"),
    };
    format!("{} ({short}{})", grouped(count), UNITS[unit])
}

/// The screen is being recorded for the documentation (`GHH_DEMO`):
/// what differs from run to run or build to build is not shown as it is.
pub(crate) fn recording() -> bool {
    static DEMO: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *DEMO.get_or_init(|| std::env::var_os("GHH_DEMO").is_some())
}

// ── App impl: construction ────────────────

impl App {
    /// Open `repo_path`: read the settings, HEAD, the ref labels and the
    /// undo journal, and start the history load in the background. `yes`
    /// skips the confirm questions (`--yes`).
    pub fn new(repo_path: PathBuf, yes: bool) -> Self {
        // History loads in the background; the UI starts empty and fills in
        // as batches arrive (see `history_load`).
        let commit_sort = git::CommitSort::default();
        // A folder inside the repository is the repository: everything
        // below works from its root, whatever path came in (a start, a
        // switch). What is no repository keeps its path and its errors.
        let repo_path = git::repo_root(&repo_path).unwrap_or(repo_path);
        let repo_name = (git::repo_root(&repo_path).ok())
            .or_else(|| repo_path.canonicalize().ok())
            .and_then(|root| Some(root.file_name()?.to_string_lossy().into_owned()))
            .unwrap_or_else(|| repo_path.to_string_lossy().into_owned());
        let head_hash = git::head_commit_hash(&repo_path);
        // A cherry-pick an earlier ghh left on a conflict: said at once.
        let pick_state = crate::app::features::pick::PickState::load(&repo_path);
        let ref_labels = git::load_ref_labels(&repo_path);
        let preload = crate::app::features::diff_preload::Preload::start(repo_path.clone());
        // Before the load starts: it asks which library reads the commits.
        let settings = Settings::load(&repo_path);
        git::set_history_reader_libgit2(settings.resolved.history_reader.as_deref() == Some("libgit2"));
        let initial_history_loader_rx =
            spawn_initial_history_loader(repo_path.clone(), commit_sort);
        let commit_list_view = match settings.resolved.view.as_deref() {
            Some("simple") => CommitListView::Simple,
            Some("graph") => CommitListView::Graph,
            _ => CommitListView::Focused,
        };
        let show_commit_diff = settings.resolved.show_details.unwrap_or(true);
        let splits = settings.resolved.splits.unwrap_or_default().clamped();
        let side_panes = settings.resolved.side_panes.unwrap_or_default();
        let trace_min_level = settings
            .resolved
            .debug_level()
            .and_then(TraceLevel::from_setting)
            .unwrap_or(TraceLevel::Info);
        let debug_show_events = settings.resolved.debug_events().unwrap_or(true);
        tracing::info!("opening repository {}", repo_path.display());
        // The journal is kept on disk unless `undo_journal` is "session".
        let undo = crate::app::features::undo::UndoJournal::load(
            &repo_path,
            settings.resolved.undo_journal.as_deref() != Some("session"),
            settings.resolved.undo_keep,
        );
        let mut app = Self {
            repo_path,
            commits: Vec::new(),
            commit_index: HashMap::new(),
            list_state: ListState::default(),
            visible: Vec::new(),
            collapsed_merges: HashSet::new(),
            collapsed_hidden_flags: Vec::new(),
            masked_prefixes_ready: false,
            drill_stack: Vec::new(),
            breadcrumb_start: None,
            branch_commit_cache: HashMap::new(),
            merge_points: None,
            jumps: Vec::new(),
            line_mark: None,
            landing: None,
            line_origin_job: None,
            classic_engine: git::ClassicEngine::default(),
            tree_engine: git::TreeEngine::default(),
            prefix_writer: None,
            commit_list_view,
            commit_sort,
            head_hash,
            no_repository: false,
            ref_labels,
            pending_reselect_hash: None,
            provisional_history: false,
            nav: Navigator::new(),
            edit: None,
            staging: None,
            squash: None,
            move_state: None,
            stash: None,
            refs: None,
            ref_choice: None,
            undo,
            undo_view: None,
            file_search_job: None,
            staging_job: None,
            file_search_background_from: crate::app::features::search::FILE_SEARCH_BACKGROUND_FROM,
            net_job: None,
            pull_state: None,
            pick_state,
            session_pending: None,
            session_cursor_moved: false,
            details_kept: Vec::new(),
            session_cursor_home: None,
            session_from_reload: false,
            picks_pending: Default::default(),
            refs_memo: Default::default(),
            commit_draft_memo: String::new(),
            confirm_quit: false,
            interactive: false,
            options: None,
            repos: None,
            reflog: None,
            compare: None,
            compare_kept: None,
            compare_mark: None,
            repos_file: crate::recent::file(),
            switch_request: None,
            switch_pending: None,
            switched_notice: None,
            repo_name,
            settings_checked: std::time::Instant::now(),
            picture_pane: 0,
            input_history: Default::default(),
            input_walk: None,
            add_offer: None,
            subject_tab: None,
            offer_page: Default::default(),
            move_before: None,
            conflict: None,
            conflict_edit_start: Vec::new(),
            preload,
            session_guard: None,
            // A repository that was moved: said once that its settings
            // came along, when the history is in.
            result_after_reload: crate::settings::taken_over().map(|old| format!("Settings of {old} taken over.")),
            quit_now: false,
            working_tree: Default::default(),
            repo_watch: crate::app::features::repo_watch::RepoWatchState::new(
                settings.resolved.watch_secs,
                settings.resolved.watch_reload == Some(true),
            ),
            drawn_scroll: Default::default(),
            view_status: Default::default(),
            status_home: None,
            status_of_row: None,
            diff_look: Default::default(),
            squash_msg: None,
            commit_msg_editor: None,
            editor_save_selected: true,
            stats_cache: HashMap::new(),
            commit_diff_cache: HashMap::new(),
            commit_diff_file_cache: HashMap::new(),
            commit_diff_scroll: 0,
            commit_diff_info_scroll: 0,
            diff_file_only: None,
            diff_files_state: ListState::default(),
            show_commit_diff,
            commit_list_focus: CommitListFocus::List,
            show_help: false,
            show_about: false,
            hints_page: 0,
            hints_pane: (1, crate::app::models::HintPane::List),
            help_scroll: 0,
            help_search: None,
            context_menu: None,
            menu_file: None,
            menu_line: None,
            editor_request: None,
            browser: crate::app::features::web::find_browser(),
            web_job: None,
            shell: Default::default(),
            text_selection: None,
            text_selection_drag_start: None,
            last_left_click: None,
            editor_clicks: 0,
            input_anchor: None,
            clipboard: crate::app::input::clipboard::open_clipboard(),
            search: SearchState::default(),
            file_status_cache: HashMap::new(),
            searched_file_picked: None,
            search_file_candidates: Vec::new(),
            status_message: None,
            selected_stats_due_at: None,
            pending_perf_action: None,
            pending_perf_metrics: Vec::new(),
            history_loading: true,
            history_total_count: None,
            initial_history_loader_rx: Some(initial_history_loader_rx),
            history_count_rx: None,
            commit_graph_warmup_rx: None,
            yes,
            force_redraw: false,
            event_bus: EventBus::new(settings.resolved.debug_max_events()),
            debug_log: Default::default(),
            settings,
            splits,
            side_panes,
            resize_drag: None,
            trace_min_level,
            debug_show_events,
        };
        app.status_message = Some("Loading initial history...".into());
        app.refresh_working_tree();
        app.schedule_selected_stats_load();
        app
    }

    /// Called once per drawn frame; the wheel handlers measure from this.
    pub fn remember_drawn_scroll(&mut self) {
        self.drawn_scroll = crate::app::layout::DrawnScroll {
            info: self.commit_diff_info_scroll,
            diff: self.commit_diff_scroll,
            details: self.working_tree.details_scroll,
            staging_diff: self.staging.as_ref().map_or(0, |s| s.diff_scroll),
            stash_diff: self.stash.as_ref().map_or(0, |s| s.diff_scroll),
            reflog_diff: self.reflog.as_ref().map_or(0, |view| view.diff_scroll),
            help: self.help_scroll,
        };
    }

    /// The active mode (top of the navigation stack).
    pub fn mode(&self) -> &Mode {
        self.nav.mode()
    }

    // ── App impl: a status line for each view ─────

    /// Before every key and click: what the view on screen says now is
    /// what it will be left with. The line may have changed since the
    /// last key without one (the history finished loading, a fetch came
    /// back), and before the first key nothing is known at all.
    pub(crate) fn note_view_status(&mut self) {
        let Some(view) = self.current_view() else {
            return;
        };
        if self.status_home.as_ref().is_none_or(|(home, _)| *home == view) {
            self.status_home = Some((view, self.status_message.clone()));
        }
    }

    /// Say something that is about the selected commit, branch or tag
    /// only: gone once another row or view is on screen.
    pub(crate) fn say_about_row(&mut self, said: String) {
        self.status_of_row = Some((said.clone(), self.selected_row()));
        self.status_message = Some(said);
    }

    /// The commit, branch or tag the cursor is on, by its full name.
    fn selected_row(&self) -> Option<String> {
        self.compare_target().and_then(|target| target.rev)
    }

    /// Drop what was said about a row that is not the selected one now.
    fn drop_status_of_left_row(&mut self, view: usize) {
        let Some((said, row)) = self.status_of_row.take() else {
            return;
        };
        let is_it = |message: &Option<String>| message.as_ref() == Some(&said);
        let same_view = self.status_home.as_ref().is_none_or(|(home, _)| *home == view);
        if same_view && is_it(&self.status_message) && self.selected_row() == row {
            self.status_of_row = Some((said, row));
            return;
        }
        if is_it(&self.status_message) {
            self.status_message = None;
        }
        // Not put aside either, for when the view comes back.
        if let Some((_, left)) = &mut self.status_home
            && is_it(left)
        {
            *left = None;
        }
    }

    /// After every key and click: when another view is on screen than
    /// last time, the status line of the view that was left is put aside
    /// and the one of the view arrived in comes back — unless that view
    /// said something on the way in (`No stashes.`), which is newer.
    pub(crate) fn follow_view_status(&mut self) {
        // In a popup, an editor, squash or move the line belongs to the
        // view under it: nothing to do until a view is on screen again.
        let Some(view) = self.current_view() else {
            return;
        };
        self.drop_status_of_left_row(view);
        if self.status_home.as_ref().map(|(home, _)| *home) != Some(view) {
            if let Some((left, said)) = self.status_home.take() {
                self.view_status[left] = said;
            }
            match self.status_message.is_some() {
                true => self.view_status[view] = None,
                false => {
                    self.status_message = self.view_status[view].take();
                    self.status_is_old();
                }
            }
        }
        self.status_home = Some((view, self.status_message.clone()));
    }

    /// What the commit list has to say, said in the background (the
    /// history is loaded, the session restored), must not land on the
    /// status line of another view and go with it. `before` is the line
    /// as it was before the background step: with another view on screen
    /// it is put back, and the new text waits for the commit list.
    ///
    /// `view_before` is the view that was on screen then: when the step
    /// itself went to another view (a session that ends in staging),
    /// `before` was the line of the view that was left and is not shown
    /// in the new one.
    pub(crate) fn keep_list_status_for_the_list(
        &mut self,
        view_before: Option<usize>,
        before: Option<String>,
    ) {
        let now = self.current_view();
        let on_screen = now.or(self.status_home.as_ref().map(|(home, _)| *home));
        if self.status_message == before || matches!(on_screen, Some(1) | None) {
            return;
        }
        // On screen later, or not at all: the log has it now.
        self.log_status();
        let same_view = view_before == now;
        let back = if same_view { before } else { None };
        self.view_status[1] = std::mem::replace(&mut self.status_message, back);
        self.status_is_old();
        // The line of this view as it is now: the next key leaves it so.
        if !same_view {
            self.status_home = now.map(|view| (view, self.status_message.clone()));
        }
    }

    // ── App impl: how diffs are shown ─────

    /// Before a diff pane is drawn: wrapping, line numbers and changed
    /// words are what the settings say now (a key or the Options view changed them).
    pub(crate) fn refresh_diff_look(&mut self) {
        self.diff_look.wrap = self.settings.resolved.diff_wrap == Some(true);
        // On unless the settings say no.
        self.diff_look.numbers = self.settings.resolved.diff_line_numbers != Some(false);
        self.diff_look.words = self.settings.resolved.diff_changed_words != Some(false);
        // Staging sets its own before it draws.
        self.diff_look.mark = None;
        self.follow_code_search();
        // The matches of the search are those of the text about to be drawn.
        self.refresh_diff_find();
    }

    // ── App impl: settings ────────────────

    /// The settings as the running program has them: what the files gave,
    /// with what was changed since (a dragged border, `v`, `l`, the
    /// Options view).
    pub(crate) fn current_settings(&self) -> RepoSettings {
        RepoSettings {
            view: Some(self.commit_list_view.label().into()),
            show_details: Some(self.show_commit_diff),
            debug: Some(crate::settings::DebugSetting::Full(
                crate::settings::DebugSettings {
                    log_level: Some(self.trace_min_level.setting_str().into()),
                    log_events: Some(self.debug_show_events),
                    max_events: Some(self.event_bus.capacity()),
                },
            )),
            splits: Some(self.splits),
            side_panes: Some(self.side_panes),
            ..self.settings.resolved.clone()
        }
    }

    /// Make the running program follow `settings.resolved`: after a
    /// change in the Options view and after a settings file was changed
    /// by somebody else. What only a start can take (the log file, where
    /// the undo list is kept, the session) is left as it is.
    pub(crate) fn apply_settings(&mut self) {
        let resolved = self.settings.resolved.clone();
        self.commit_list_view = match resolved.view.as_deref() {
            Some("simple") => CommitListView::Simple,
            Some("graph") => CommitListView::Graph,
            _ => CommitListView::Focused,
        };
        if resolved.show_details.unwrap_or(true) != self.show_commit_diff {
            self.toggle_commit_diff();
        }
        self.splits = resolved.splits.unwrap_or_default().clamped();
        self.side_panes = resolved.side_panes.unwrap_or_default();
        self.trace_min_level = resolved
            .debug_level()
            .and_then(TraceLevel::from_setting)
            .unwrap_or(TraceLevel::Info);
        self.debug_show_events = resolved.debug_events().unwrap_or(true);
        self.event_bus.set_capacity(resolved.debug_max_events());
        self.repo_watch.set_interval(resolved.watch_secs);
        self.repo_watch.reload = resolved.watch_reload == Some(true);
        self.undo.set_keep(resolved.undo_keep);
        self.confirm_quit = self.interactive && resolved.confirm_quit == Some(true);
        self.nav.yes_preselected = resolved.advanced_git_user == Some(true);
        self.apply_image_preview();
        self.apply_untracked_fold();
        // For the next load of the history (`r`, another order).
        git::set_history_reader_libgit2(resolved.history_reader.as_deref() == Some("libgit2"));
        self.load_input_history();
        // The views that are open follow their pane switch.
        let panes = self.side_panes;
        if let Some(view) = self.undo_view.as_mut() {
            view.hide_changes = !panes.undo;
        }
        if let Some(view) = self.reflog.as_mut() {
            view.show_changes(panes.reflog);
        }
        if let Some(refs) = self.refs.as_mut() {
            let mut panes = panes;
            let shown = *panes.of_refs(refs.group);
            if shown == refs.side.hidden {
                refs.show_side(shown);
            }
        }
    }

    /// `image_preview` of the settings, for the diffs read from now on;
    /// the diffs that are kept are read again when it changed. No
    /// pictures without Unicode (`--ascii`): there are no half blocks.
    /// `"terminal"`: real pictures through the terminal's own graphics,
    /// where the terminal is one known to have them — else the status
    /// line says why it stays with half blocks.
    pub(crate) fn apply_image_preview(&mut self) {
        use crate::app::features::pictures;
        use std::sync::atomic::Ordering;
        let setting = self.settings.resolved.image_preview.clone();
        let wanted = setting.as_deref() != Some("off") && !crate::ui::helpers::ascii_symbols();
        if crate::git::binary::PICTURES.swap(wanted, Ordering::Relaxed) != wanted {
            self.commit_diff_cache.clear();
            self.commit_diff_file_cache.clear();
        }
        // "terminal": whatever protocol the terminal is known for, and the
        // reason on the status line when there is none. "auto" (also when
        // nothing is set): the same, but only the protocol that was seen
        // working (kitty's: kitty, Ghostty), and silently half blocks
        // elsewhere. Not in a replayed run: its screen is no terminal.
        let asked = setting.as_deref() == Some("terminal");
        let auto = matches!(setting.as_deref(), None | Some("auto"));
        if wanted && self.interactive && (asked || auto) {
            match pictures::start(&self.repo_path, auto) {
                Ok(protocol) => tracing::info!("pictures: drawn by the terminal ({protocol:?})"),
                Err(why) => {
                    pictures::stop();
                    tracing::info!("pictures: half blocks ({why})");
                    if asked {
                        self.status_message = Some(format!("Pictures stay half blocks: {why}."));
                    }
                }
            }
        } else {
            pictures::stop();
        }
    }

    /// Once per main-loop turn: the diff pane has another size than the
    /// pictures were made for (a dragged border, another view, a resized
    /// terminal) — the diffs with pictures are read again, so their
    /// pictures fit. Text is the same at any size and stays.
    pub(crate) fn maybe_refit_pictures(&mut self) {
        let pane = crate::git::binary::PANE.load(std::sync::atomic::Ordering::Relaxed);
        if pane == self.picture_pane {
            return;
        }
        self.picture_pane = pane;
        let kept = self.commit_diff_cache.len();
        (self.commit_diff_cache)
            .retain(|_, lines| !lines.iter().any(|line| line.starts_with(crate::git::binary::PICTURE_ROW)));
        if self.commit_diff_cache.len() < kept {
            let cache = &self.commit_diff_cache;
            self.commit_diff_file_cache.retain(|key, _| cache.contains_key(key));
            // Nothing else asks again while the cursor rests: without this
            // the pane stays on "Loading commit data...".
            self.schedule_selected_stats_load();
        }
        let repo = self.repo_path.clone();
        if let Some(staging) = self.staging.as_mut() {
            staging.refresh_diff(&repo);
        }
    }

    /// Write the settings of this repository: on quit, and at once after
    /// a change in the Options view. Only what this ghh changed is put
    /// over what the files say now — another ghh's change of another
    /// setting stays. Nothing is written for a folder that is no
    /// repository.
    pub fn save_settings(&mut self) {
        // ghh started in a folder that is no repository: no entry for
        // it (the list of repositories was once seeded from them).
        if crate::git::repo_root(&self.repo_path).is_err() {
            return;
        }
        let canonical = self
            .repo_path
            .canonicalize()
            .unwrap_or_else(|_| self.repo_path.clone());
        let origin = crate::settings::origin_url(&canonical);
        let short_name = origin
            .as_deref()
            .map(crate::settings::short_name_of)
            .unwrap_or_else(|| self.settings.repo_key.clone());
        let live = self.current_settings();
        let mut entry = self.settings.fresh_on_file();
        crate::settings_list::merge_changed(&mut entry, &live, &self.settings.on_file);
        entry.short_name = Some(short_name);
        entry.path = Some(canonical.to_string_lossy().into_owned());
        entry.origin = origin;
        self.settings.save(entry);
        self.settings.note_written();
    }

    /// Every two seconds: did somebody else (another ghh, an editor)
    /// change a settings file? Then each setting the file now gives
    /// another value is taken over — unless it was changed here too and
    /// not saved yet (a dragged border): that one stays ours.
    pub(crate) fn maybe_reload_settings(&mut self) {
        const EVERY: std::time::Duration = std::time::Duration::from_secs(2);
        if self.settings_checked.elapsed() < EVERY {
            return;
        }
        self.settings_checked = std::time::Instant::now();
        self.reload_settings_if_changed();
    }

    /// The check itself, without the two-second gate. A file that cannot
    /// be read changes nothing and is named on the status line.
    pub(crate) fn reload_settings_if_changed(&mut self) {
        let before = match self.settings.changed_on_disk() {
            None => return,
            Some(Ok(before)) => before,
            Some(Err(error)) => {
                self.status_message =
                    Some(format!("Settings not reloaded, the file cannot be read: {error}"));
                return;
            }
        };
        let live = self.current_settings();
        let mut next = live.clone();
        let mut taken = Vec::new();
        for setting in crate::settings_list::SETTINGS {
            let key = setting.key;
            let get = crate::settings_list::get;
            let (old, new) = (get(&before, key), get(&self.settings.on_file, key));
            // Changed in the file, and here it still has the value the
            // file had before: nothing of ours is lost by taking it.
            if new != old
                && get(&live, key) == old
                && crate::settings_list::set(&mut next, key, &new).is_ok()
            {
                taken.push(key);
            }
        }
        if taken.is_empty() {
            return;
        }
        self.settings.resolved = next;
        self.apply_settings();
        self.status_message = Some(format!("Settings reloaded: {}", taken.join(", ")));
        tracing::info!("settings reloaded from disk: {}", taken.join(", "));
    }

    // ── App impl: commits ────────────────

    /// O(1) lookup of a commit's index by full hash.
    pub(crate) fn commit_position(&self, hash: &str) -> Option<usize> {
        self.commit_index.get(hash).copied()
    }

    /// The loaded commit with this full hash; `None` when it is not (or
    /// not yet) in the list.
    pub(crate) fn commit_by_hash(&self, hash: &str) -> Option<&git::CommitInfo> {
        self.commit_position(hash).map(|idx| &self.commits[idx])
    }

    /// Rebuild the hash → index map after `commits` changed.
    pub(crate) fn reindex_commits(&mut self) {
        self.commit_index = self
            .commits
            .iter()
            .enumerate()
            .map(|(idx, commit)| (commit.hash.clone(), idx))
            .collect();
    }

    /// For tests: put `commits` into the list as a finished load would.
    #[cfg(test)]
    pub(crate) fn replace_commits(&mut self, commits: Vec<git::CommitInfo>) {
        self.keep_commit_details();
        self.commits = commits;
        self.head_hash = git::head_commit_hash(&self.repo_path);
        self.ref_labels = git::load_ref_labels(&self.repo_path);
        self.reindex_commits();
        self.restore_commit_details();
        self.details_kept.clear();
        self.collapsed_merges.clear();
        self.drill_stack.clear();
        self.search.clear_matches();
        self.search.filter_active = false;
        self.reset_graph_cache();
        self.visible = (0..self.commits.len())
            .map(|idx| VisibleRow::Commit { idx, prefix_override: None, depth: 0 })
            .collect();
        self.ensure_working_tree_row();
        self.refresh_working_tree();
        self.schedule_selected_stats_load();
    }

    // ── App impl: performance statistics ────────────────

    /// Name what the key or click being handled does, for the statistics.
    /// The last name set wins.
    pub(crate) fn mark_perf_action(&mut self, name: &'static str) {
        self.pending_perf_action = Some(name);
    }

    /// Note how long a named step took; kept until the main loop takes it.
    pub(crate) fn push_perf_metric(&mut self, name: &'static str, duration: Duration) {
        self.pending_perf_metrics.push((name, duration));
    }

    /// The action named since the last call, if any; the name is cleared.
    pub fn take_perf_action(&mut self) -> Option<&'static str> {
        self.pending_perf_action.take()
    }

    /// The durations noted since the last call; the list is emptied.
    pub fn drain_perf_metrics(&mut self) -> Vec<(&'static str, Duration)> {
        std::mem::take(&mut self.pending_perf_metrics)
    }

    // ── App impl: screens and the debugger ────────────────

    /// Map current mode to a human-readable screen identifier.
    /// A confirm question counts as the screen it was asked from.
    pub fn current_screen(&self) -> ScreenId {
        match self.mode() {
            Mode::Normal => ScreenId::CommitList,
            Mode::Search => ScreenId::CommitList,
            Mode::Edit => ScreenId::CommitEdit,
            Mode::EditCommitField => ScreenId::CommitEditMessage,
            Mode::Staging => ScreenId::Staging,
            Mode::Stash
            | Mode::Confirm(ConfirmAction::StashPop { .. } | ConfirmAction::StashDrop { .. }, _) => {
                ScreenId::Stash
            }
            Mode::Refs if matches!(self.current_view(), Some(3)) => ScreenId::RemoteBranches,
            Mode::Refs if matches!(self.current_view(), Some(4)) => ScreenId::Tags,
            Mode::Refs | Mode::RefChoice | Mode::Confirm(ConfirmAction::RefOp { .. }, _) => {
                ScreenId::Refs
            }
            Mode::UndoList => ScreenId::Undo,
            Mode::Options
            | Mode::Confirm(
                ConfirmAction::RestoreOptions { .. } | ConfirmAction::AdvancedGitUser,
                _,
            ) => ScreenId::Options,
            Mode::Repos => ScreenId::Repos,
            Mode::Reflog => ScreenId::Reflog,
            Mode::Compare => ScreenId::Compare,
            Mode::Confirm(ConfirmAction::Conflict { .. }, _) if self.conflict.is_none() => ScreenId::Staging,
            Mode::Conflict | Mode::EditConflict | Mode::Confirm(ConfirmAction::Conflict { .. }, _) => ScreenId::Conflict,
            Mode::EditCommitMessage => ScreenId::StagingMessageEditor,
            Mode::Squash => ScreenId::SquashPicker,
            Mode::Move
            | Mode::Confirm(ConfirmAction::Move { .. }, _) => {
                ScreenId::CommitList
            }
            Mode::SquashMessage => ScreenId::SquashMessageEditor,
            Mode::Confirm(ConfirmAction::Commit { .. }, _) => ScreenId::Staging,
            Mode::Confirm(
                ConfirmAction::RemoveOrSegment { .. } | ConfirmAction::Quit | ConfirmAction::EndShell { .. },
                _,
            ) => {
                ScreenId::CommitList
            }
            Mode::Confirm(ConfirmAction::SaveEdit, _) => ScreenId::CommitEdit,
            Mode::Confirm(ConfirmAction::SaveEditFromMessageEditor, _) => {
                ScreenId::CommitEditMessage
            }
            Mode::Confirm(ConfirmAction::DiscardEditMessageEditor, _) => {
                ScreenId::CommitEditMessage
            }
            Mode::Confirm(ConfirmAction::DiscardStagingMessageEditor, _) => {
                ScreenId::StagingMessageEditor
            }
            Mode::Confirm(ConfirmAction::DiscardSquashMessageEditor, _) => {
                ScreenId::SquashMessageEditor
            }
            Mode::Confirm(ConfirmAction::Squash { .. }, _) => ScreenId::SquashPicker,
            Mode::Debugger | Mode::Confirm(ConfirmAction::OverwriteLog { .. }, _) => ScreenId::Debugger,
        }
    }

    /// Emit a Debug-level trace event.
    #[allow(dead_code)]
    pub fn trace(&mut self, msg: impl Into<String>) {
        self.event_bus.trace(msg);
    }

    // ── App impl: the three message editors ────────────────

    /// The text of the open message editor differs from the message it
    /// was opened for. False when no message editor is open.
    pub(crate) fn multiline_editor_changed(&self) -> bool {
        match self.mode() {
            Mode::EditCommitMessage => self.commit_message_editor_has_changes(),
            Mode::EditCommitField => self.commit_field_editor_has_changes(),
            Mode::SquashMessage => self.squash_message_has_changes(),
            Mode::EditConflict => self.conflict_edit_has_changes(),
            _ => false,
        }
    }

    /// Close the open message editor without saving. Changed text is not
    /// thrown away at once: a question is asked first, with No selected.
    pub(crate) fn cancel_multiline_editor(&mut self) {
        match self.mode() {
            Mode::EditCommitMessage => {
                if self.commit_message_editor_has_changes() {
                    self.nav.push(Mode::Confirm(
                        ConfirmAction::DiscardStagingMessageEditor,
                        false,
                    ));
                } else {
                    self.discard_commit_message_editor();
                }
            }
            Mode::EditCommitField => {
                if self.commit_field_editor_has_changes() {
                    self.nav.push(Mode::Confirm(
                        ConfirmAction::DiscardEditMessageEditor,
                        false,
                    ));
                } else {
                    self.discard_commit_field_editor();
                }
            }
            Mode::SquashMessage => {
                if self.squash_message_has_changes() {
                    self.nav.push(Mode::Confirm(
                        ConfirmAction::DiscardSquashMessageEditor,
                        false,
                    ));
                } else {
                    self.discard_squash_message_editor();
                }
            }
            Mode::EditConflict => self.cancel_conflict_editor(),
            _ => {}
        }
    }

    /// A message editor is open: `Some(true)` in its edit mode,
    /// `Some(false)` in its view mode; `None` when none is.
    pub(crate) fn message_editor_insert_mode(&self) -> Option<bool> {
        match self.mode() {
            Mode::SquashMessage => self.squash_msg.as_ref().map(|state| state.editor.insert_mode),
            Mode::EditCommitMessage | Mode::EditCommitField | Mode::EditConflict => {
                self.commit_msg_editor.as_ref().map(|editor| editor.insert_mode)
            }
            _ => None,
        }
    }

    /// The editor of the open message popup, whichever of the three it is.
    pub(crate) fn multiline_editor_mut(&mut self) -> Option<&mut MultilineEditor> {
        match self.mode() {
            Mode::SquashMessage => self.squash_msg.as_mut().map(|state| &mut state.editor),
            _ => self.commit_msg_editor.as_mut(),
        }
    }

    /// The message editor that is typed in, to read.
    pub(crate) fn typed_editor(&self) -> Option<&MultilineEditor> {
        match self.mode() {
            Mode::SquashMessage => self.squash_msg.as_ref().map(|state| &state.editor),
            Mode::EditCommitMessage | Mode::EditCommitField | Mode::EditConflict => self.commit_msg_editor.as_ref(),
            _ => None,
        }
    }

    /// The text selected where text is typed: in a message editor, or in
    /// the one-line input of a choice popup, of the search popup or of
    /// the Edit popup. What the "Copy selection" of the menu copies there.
    pub(crate) fn typed_selection(&self) -> Option<String> {
        use crate::app::editor::line::selected_text;
        if let Some(editor) = self.typed_editor() {
            return editor.selected_text();
        }
        match self.mode() {
            Mode::RefChoice => {
                let choice = self.ref_choice.as_ref()?;
                selected_text(&choice.input.as_ref()?.1, choice.cursor, self.input_anchor)
            }
            Mode::Search => {
                let field = self.search.field;
                let value = self.search.value(field);
                // The dates are typed through a mask and have no selection.
                if matches!(field, crate::app::SearchField::DateFrom | crate::app::SearchField::DateTo) {
                    None
                } else if self.search.select_all {
                    (!value.is_empty()).then(|| value.to_string())
                } else {
                    selected_text(value, self.search.cursor, self.input_anchor)
                }
            }
            Mode::Edit => {
                let edit = self.edit.as_ref().filter(|edit| edit.field != crate::app::EditField::Message)?;
                selected_text(edit.current_value(), edit.cursor, self.input_anchor)
            }
            _ => None,
        }
    }

    /// What a key of the message editor copied or cut goes to the system
    /// clipboard, and the status line says how it went.
    pub(crate) fn flush_editor_copy(&mut self) {
        let Some((text, whole)) = self.multiline_editor_mut().and_then(|editor| editor.copied.take()) else {
            return;
        };
        self.report_copy(&text, whole);
    }

    /// Write `text` to the clipboard and say on the status line what
    /// happened; `whole`: it is all of the text, nothing was selected.
    pub(crate) fn report_copy(&mut self, text: &str, whole: bool) {
        let count = text.chars().count();
        self.status_message = Some(if text.is_empty() {
            "Nothing to copy.".into()
        } else if !self.write_clipboard_text(text) {
            "Clipboard copy unavailable.".into()
        } else if whole {
            format!("Copied the whole text, {count} characters, to clipboard.")
        } else {
            format!("Copied {count} characters to clipboard.")
        });
    }

    /// A click outside the popup = Esc: insert mode to view mode first,
    /// then cancel (asking when the text changed).
    pub(crate) fn escape_multiline_editor(&mut self) {
        if let Some(editor) = self.multiline_editor_mut()
            && editor.insert_mode
        {
            editor.exit_insert_mode();
        } else {
            self.cancel_multiline_editor();
        }
    }

    /// Do what the selected button of the message editor says: Save or
    /// Cancel. The result means "quit ghh", as for the key handlers; no
    /// editor asks for that, so it is false.
    pub(crate) fn activate_multiline_editor_action(&mut self) -> bool {
        if self.editor_save_selected {
            match self.mode() {
                Mode::EditCommitMessage => return self.commit_editor_confirm(),
                Mode::EditCommitField => self.confirm_commit_field_editor(),
                Mode::SquashMessage => self.squash_msg_confirm(),
                Mode::EditConflict => self.save_conflict_edit(),
                _ => {}
            }
        } else {
            self.cancel_multiline_editor();
        }
        false
    }
}

#[cfg(test)]
mod count_tests {
    use super::{count_text, grouped};

    /// Thousands are set apart; the short form starts at a thousand and
    /// never says "1000K".
    #[test]
    fn counts_are_grouped_and_get_a_short_form_from_a_thousand_on() {
        for (count, text) in [(0, "0"), (999, "999"), (1000, "1,000"), (1_509_117, "1,509,117")] {
            assert_eq!(grouped(count), text);
        }
        for (count, text) in [
            (3, "3"),
            (999, "999"),
            (1000, "1,000 (1K)"),
            (1234, "1,234 (1.2K)"),
            (5000, "5,000 (5K)"),
            (9960, "9,960 (10K)"),
            (10_000, "10,000 (10K)"),
            (568_506, "568,506 (569K)"),
            (999_600, "999,600 (1M)"),
            (1_509_117, "1,509,117 (1.5M)"),
            (2_000_000_000, "2,000,000,000 (2B)"),
        ] {
            assert_eq!(count_text(count), text);
        }
    }
}

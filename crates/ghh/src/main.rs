//! `ghh` entry point. Reads the command line, then does one of three
//! things: prints (`faq`, `features`), modifies one commit without a UI
//! (`--hash`), or runs the TUI. For the TUI this file owns the terminal
//! (raw mode, alternate screen, restore on every way out), the event
//! loop, the hang watchdog and the wiring of the trace log.

mod app;
mod automation;
mod events;
mod faq;
mod features;
mod git;
mod recent;
mod settings;
mod settings_list;
mod stats;
#[cfg(test)]
mod test_env;
mod tracer;
mod ui;

use automation::{AutomationCommand, load_automation_commands};
use clap::Parser;
use crossterm::{
    cursor::Show,
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, backend::CrosstermBackend};
#[cfg(unix)]
use signal_hook::consts::signal::{SIGHUP, SIGQUIT};
use signal_hook::consts::signal::{SIGINT, SIGTERM};
use signal_hook::flag as signal_flag;
use std::cell::Cell;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
};
use std::time::Instant;

/// The static Linux binary (musl) takes its memory from mimalloc. With
/// musl's own allocator the commits of a large repository load half again
/// as slowly: every commit is a few small allocations, from several threads.
#[cfg(target_env = "musl")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// Maximum number of already-buffered input events handled between two redraws.
const MAX_EVENT_BATCH: usize = 64;

/// Buffered stdout: one large write per frame instead of thousands of tiny
/// ones. Unbuffered bursts can split escape sequences across writes, which
/// macOS Terminal.app has been seen to mis-render under load (stale
/// dim/bright cells).
type Tui = Terminal<CrosstermBackend<io::BufWriter<io::Stdout>>>;

/// What the main thread is doing. A forced exit writes it to the log: it
/// says where the main thread was when it did not leave by itself.
#[derive(Clone, Copy)]
enum Stage {
    Start,
    Turn,
    Draw,
    Wait,
    Input,
    Restore,
    Save,
    End,
}

static STAGE: AtomicU8 = AtomicU8::new(Stage::Start as u8);

impl Stage {
    const ALL: [(Stage, &str); 8] = [
        (Stage::Start, "the start"),
        (Stage::Turn, "a turn of the loop"),
        (Stage::Draw, "the draw of a frame"),
        (Stage::Wait, "the wait for input"),
        (Stage::Input, "the reading of input"),
        (Stage::Restore, "the restore of the terminal"),
        (Stage::Save, "the saving of settings and session"),
        (Stage::End, "the end of main"),
    ];

    /// The main thread is here from now on.
    fn enter(self) {
        STAGE.store(self as u8, Ordering::Relaxed);
    }

    /// Where the main thread is, in words.
    fn now() -> &'static str {
        let at = STAGE.load(Ordering::Relaxed);
        Self::ALL.iter().find(|(stage, _)| *stage as u8 == at).map_or("?", |(_, name)| name)
    }
}

/// Main-loop silence after which the hang watchdog considers the UI stuck.
const HANG_THRESHOLD_MS: u64 = 2_000;

/// Main-loop silence after which the watchdog exits on its own, without any
/// tty input. A detached/orphaned process (no terminal to type q into) used
/// to spin at 100% CPU forever — instances were found 17 h deep.
const HANG_SELF_EXIT_MS: u64 = 5 * 60 * 1_000;

/// The fixed part of the `--version` text; `version_text` adds the
/// settings path, which is known only when the program runs.
const VERSION_INFO: &str = concat!(
    "— ",
    "GIT Handy Helper",
    "\n",
    env!("CARGO_PKG_DESCRIPTION"),
    "\n",
    "Author: Arunas Ivanauskas\n",
    "Version: ",
    env!("CARGO_PKG_VERSION"),
    "\n",
    "Build hash: ",
    env!("GIT_HELPER_BUILD_HASH"),
    "\nBuild date: ",
    env!("GIT_HELPER_BUILD_DATE"),
);
/// Printed above the `--help` text.
const HELP_INFO: &str = concat!(
    env!("CARGO_BIN_NAME"),
    " — ",
    "GIT Handy Helper",
    "\nAuthor: Arunas Ivanauskas\nVersion: ",
    env!("CARGO_PKG_VERSION"),
    "\nBuild hash: ",
    env!("GIT_HELPER_BUILD_HASH"),
    "\nBuild date: ",
    env!("GIT_HELPER_BUILD_DATE"),
);

/// What `ghh --version` prints: name, description, author, version, build,
/// and the settings file this user's ghh reads.
fn version_text() -> String {
    format!(
        "{VERSION_INFO}\nConfig: {}",
        settings::global_settings_path().display()
    )
}

#[derive(Parser)]
#[command(name = env!("CARGO_BIN_NAME"))]
#[command(version = VERSION_INFO)]
#[command(about = env!("CARGO_PKG_DESCRIPTION"))]
#[command(before_help = HELP_INFO)]
struct Cli {
    /// Commit hash to modify (enables non-interactive mode)
    #[arg(long)]
    hash: Option<String>,

    /// New commit message
    #[arg(long = "mod-commit")]
    mod_commit: Option<String>,

    /// New author name
    #[arg(long = "mod-author")]
    mod_author: Option<String>,

    /// New author email
    #[arg(long = "mod-email")]
    mod_email: Option<String>,

    /// New date: "YYYY-MM-DD", "YYYY-MM-DD HH:MM", "YYYY-MM-DD HH:MM:SS", or Unix timestamp
    #[arg(long = "mod-date")]
    mod_date: Option<String>,

    /// Path to a git repository (default: current directory)
    #[arg(long, visible_alias = "repo", default_value = ".")]
    path: PathBuf,

    /// Path to a git repository, positional form: `ghh ~/repo`
    #[arg(value_name = "REPO", conflicts_with = "path")]
    repo_positional: Option<PathBuf>,

    /// Pause this many milliseconds between emitted automation keys
    #[arg(long, default_value_t = 0)]
    auto_delay: u64,

    /// Keys/commands to replay for automation.
    /// Either a comma-separated list (e.g. "ARROW_DOWN,ARROW_DOWN,ENTER,SLEEP 500")
    /// or a path to a .txt file where each line is one command:
    ///   KEY_PRESS <KEY_NAME>  — emit a key
    ///   SLEEP <ms>            — sleep N milliseconds
    ///   # ...                 — comment (ignored)
    #[arg(long)]
    auto: Option<String>,

    /// Auto-confirm destructive actions (skip confirmation dialogs).
    #[arg(short = 'y', long)]
    yes: bool,

    /// Draw the commit graph with plain ASCII glyphs (also: GHH_ASCII=1).
    /// For terminals/fonts that render the Unicode box glyphs poorly.
    #[arg(long)]
    ascii: bool,

    /// Write trace/debug log to this file (default: /tmp/ghh/logs.txt, or
    /// the settings `logs` value; "off" disables). Supports {} date tokens,
    /// e.g. logs-{YYYY-MM-DD-HH-mm-SS}.txt. A fresh file is started on each
    /// run. Tail it in a second terminal: tail -f <file>
    /// Log level is controlled by RUST_LOG (default: info).
    #[arg(long = "logs")]
    logs: Option<String>,

    /// Write every event of the debug log (F12) to this file or pipe as it
    /// happens, in the columns of that screen: what each key did, messages,
    /// what was read and how long it took. A file is begun anew on each
    /// run and may have the date tokens of --logs. A pipe: one made with
    /// mkfifo, or >(command) of the shell; ghh never waits for its reader.
    #[arg(long = "debug-log", value_name = "FILE")]
    debug_log: Option<String>,

    /// Print runtime and application statistics on exit.
    #[arg(long)]
    stats: bool,

    /// Start without restoring the last session (view, selection, search)
    /// of this repository, once. The setting `restore_session: false`
    /// turns restoring off for good.
    #[arg(long)]
    fresh: bool,

    /// Start from the previous session of this repository: the one that
    /// was replaced when two ghh were open on it and you chose to save
    /// the other one's on quit.
    #[arg(long = "previous-session", conflicts_with = "fresh")]
    previous_session: bool,

    /// Write none of ghh's own files in this run: no entry in the list of
    /// repositories, no session, no settings, no input history. They are
    /// read as always, and git actions act as always (the undo journal
    /// and the state of an unfinished pick or pull are still kept). For
    /// test runs and for a look into a repository that leaves no trace.
    #[arg(long = "no-save")]
    no_save: bool,

    /// Folder of the settings file and of the list of repositories, in
    /// place of `~/.config/ghh` (`$XDG_CONFIG_HOME/ghh`; on Windows
    /// `%APPDATA%\ghh`). Created when
    /// something is saved there.
    #[arg(long = "config-dir", value_name = "DIR")]
    config_dir: Option<PathBuf>,

    /// Write a .ghh-settings.json override into the repo on exit (afterwards
    /// the existing file keeps auto-updating without this flag).
    #[arg(long = "save-local-settings")]
    save_local_settings: bool,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(clap::Subcommand)]
enum Command {
    /// Print the FAQ: questions and the key or option that answers each.
    /// Words narrow the list: `ghh faq stash`, `ghh faq move conflict`,
    /// `ghh faq 3` (a section), `ghh faq 3.7` (one row).
    Faq {
        /// Section number, row number, or words that must all appear
        words: Vec<String>,
        /// Only rows whose answer names this key, case kept: `-k E`
        #[arg(short = 'k', long = "key", value_name = "KEY")]
        key: Vec<String>,
        /// Print the rows as a JSON array
        #[arg(long)]
        json: bool,
    },
    /// Print what ghh can do, one line per feature with its keys. Words
    /// narrow the list: `ghh features pull`, `ghh features branch delete`.
    /// With pictures: docs/FEATURES.md.
    Features {
        /// Words that must all appear in a feature
        words: Vec<String>,
        /// Write docs/FEATURES.md to standard output (`just features`)
        #[arg(long, hide = true)]
        markdown: bool,
        /// Write the table of all features to standard output (`just features`)
        #[arg(long = "list-markdown", hide = true)]
        list_markdown: bool,
        /// Print the scenes that are recorded, in order (`just features`)
        #[arg(long, hide = true)]
        scenes: bool,
        /// Print the scenes of the demo film, in order (`just demo`)
        #[arg(long = "demo-scenes", hide = true)]
        demo_scenes: bool,
    },
}

/// Everything that can end the program: each layer's error, plus terminal I/O.
#[derive(Debug, thiserror::Error)]
enum Error {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Git(#[from] git::Error),
    #[error(transparent)]
    Automation(#[from] automation::Error),
}

type Result<T> = std::result::Result<T, Error>;

/// Prints the error of `run`, if any, and sets the exit code.
fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// Parses the command line and picks what to do: `faq` and `features`
/// print and return, `--hash` modifies one commit without a UI, anything
/// else starts the TUI.
fn run() -> Result<()> {
    let process_start = Instant::now();
    // libgit2's global object cache defaults to 256 MB; walking 568k commits
    // fills it with parsed commit objects we never re-read. Cap it small
    // before any Repository opens.
    unsafe {
        let _ = libgit2_sys::git_libgit2_opts(
            libgit2_sys::GIT_OPT_SET_CACHE_MAX_SIZE as std::ffi::c_int,
            (32 * 1024 * 1024) as libc::ssize_t,
        );
    }
    // `--version` also says where the settings are read from: known only
    // when the program runs, so it is put in here and not by the derive.
    let version: &'static str = Box::leak(version_text().into_boxed_str());
    let matches = <Cli as clap::CommandFactory>::command()
        .version(version)
        .get_matches();
    let cli = <Cli as clap::FromArgMatches>::from_arg_matches(&matches)
        .unwrap_or_else(|error| error.exit());
    // Needs no repository and no terminal setup.
    if let Some(Command::Faq { words, key, json }) = &cli.command {
        faq::run(words, key, *json);
        return Ok(());
    }
    if let Some(Command::Features {
        words,
        markdown,
        list_markdown,
        scenes,
        demo_scenes,
    }) = &cli.command
    {
        features::run(words, *markdown, *list_markdown, *scenes, *demo_scenes);
        return Ok(());
    }
    // `--ascii`, or GHH_ASCII set to anything but 0.
    if cli.ascii || std::env::var_os("GHH_ASCII").is_some_and(|v| v != "0") {
        ui::helpers::ASCII_SYMBOLS.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    // Before the first file of ghh's is read or written.
    settings::set_run_files(cli.no_save, cli.config_dir.clone());
    let mut perf = cli.stats.then(|| stats::StatsCollector::new(process_start));
    let given = cli.repo_positional.unwrap_or(cli.path);
    // Started in a folder inside the repository: the same as started at
    // its root (settings key, logs, every path). Not a repository: the
    // whole path of the folder, the error is said where it is opened.
    let repo_path = git::repo_root(&given).unwrap_or_else(|_| git::real_path(&given).unwrap_or(given));

    if let Some(hash) = &cli.hash {
        // Non-interactive CLI mode
        if cli.mod_commit.is_none()
            && cli.mod_author.is_none()
            && cli.mod_email.is_none()
            && cli.mod_date.is_none()
        {
            eprintln!(
                "When using --hash, provide at least one modification flag:\n  \
                 --mod-commit, --mod-author, --mod-email, --mod-date"
            );
            std::process::exit(1);
        }
        // Confirm unless -y was passed
        if !cli.yes {
            let short = &hash[..hash.len().min(7)];
            print!("Modify commit {short}? [y/N]: ");
            io::stdout().flush()?;
            let mut input = String::new();
            io::stdin().read_line(&mut input)?;
            if !input.trim().eq_ignore_ascii_case("y") {
                println!("Aborted.");
                return Ok(());
            }
        }
        git::modify_commit(
            &repo_path,
            hash,
            cli.mod_commit.as_deref(),
            cli.mod_author.as_deref(),
            cli.mod_email.as_deref(),
            cli.mod_date.as_deref(),
        )?;
        let short = &hash[..hash.len().min(7)];
        println!("Commit {short} modified successfully.");
        if let Some(perf) = perf.as_ref() {
            print!("{}", perf.report());
        }
        return Ok(());
    }

    // TUI mode
    let automation_cmds = match &cli.auto {
        Some(spec) => load_automation_commands(spec)?,
        None => Vec::new(),
    };
    run_tui(
        repo_path,
        cli.auto_delay,
        automation_cmds,
        StartOptions {
            yes: cli.yes,
            save_local_settings: cli.save_local_settings,
            fresh: cli.fresh,
            previous_session: cli.previous_session,
            debug_log: cli.debug_log,
        },
        cli.logs.as_deref(),
        perf.as_mut(),
    )
}

// ── TUI mode: setup, event loop, teardown ───────────────────────────────────

/// Command-line switches of an interactive start.
struct StartOptions {
    /// `--yes`: destructive actions are not asked about.
    yes: bool,
    /// `--save-local-settings`.
    save_local_settings: bool,
    /// `--fresh`: do not restore the last session.
    fresh: bool,
    /// `--previous-session`: restore the session a conflict replaced.
    previous_session: bool,
    /// `--debug-log`: a file or a pipe every event goes to.
    debug_log: Option<String>,
}

/// Runs the interactive program. In order: reads the settings, starts
/// the trace log, builds the `App`, takes over the terminal, runs the
/// event loop; then gives the terminal back and saves settings and
/// session. The result is the event loop's, returned only after the
/// terminal is restored.
fn run_tui(
    repo_path: PathBuf,
    automation_delay: u64,
    automation_cmds: Vec<AutomationCommand>,
    options: StartOptions,
    log_path: Option<&str>,
    mut perf: Option<&mut stats::StatsCollector>,
) -> Result<()> {
    let StartOptions {
        yes,
        save_local_settings,
        fresh,
        previous_session,
        debug_log,
    } = options;
    // Set up tracing before entering raw mode so any startup errors still print.
    // Keep the guard alive: dropping it flushes/closes the log file.
    // Log file: CLI --logs > settings `logs` > default /tmp/ghh/logs.txt;
    // "off"/"" path or enabled:false disables. File level defaults to the
    // debug screen's level; log_events adds/removes app events.
    let loaded = settings::Settings::load(&repo_path);
    let resolved = &loaded.resolved;
    let logs_config = resolved.logs_normalized();
    let debug_level = resolved
        .debug_level()
        .and_then(events::TraceLevel::from_setting);
    let file_level = file_trace_level(
        debug_level,
        logs_config
            .log_level
            .as_deref()
            .and_then(events::TraceLevel::from_setting),
    );
    let log_spec = log_path
        .map(str::to_string)
        .or(logs_config.path)
        .unwrap_or_else(|| settings::DEFAULT_LOG_PATH.into());
    // `--logs` on the command line turns the file on even when the
    // settings say `enabled: false`.
    let enabled = log_path.is_some() || logs_config.enabled.unwrap_or(true);
    let expand = |spec: &str| {
        let canonical = git::real_path(&repo_path).unwrap_or_else(|_| repo_path.clone());
        settings::expand_log_pattern(
            spec,
            &chrono::Local::now().naive_local(),
            &loaded.repo_key,
            &settings::repo_hash(&canonical.to_string_lossy()),
        )
    };
    let log_file = (enabled && !log_spec.is_empty() && log_spec != "off").then(|| settings::log_file_here(&expand(&log_spec)));
    // Asked for by name: that it cannot be written ends the start.
    let stream = match debug_log.as_deref().map(expand) {
        Some(path) => Some(
            (events::stream::EventStream::open(&path))
                .map_err(|error| io::Error::new(error.kind(), format!("--debug-log {path}: {error}")))?,
        ),
        None => None,
    };
    let (tracing_guard, trace_rx) = tracer::setup_tracing(
        log_file.as_deref(),
        tracer::FileLogConfig {
            level: level_filter_of(file_level),
            log_events: logs_config.log_events.unwrap_or(true),
        },
    );
    log_startup();

    let app_init_started = Instant::now();
    let opening = Opening {
        yes,
        save_local_settings,
        // A replayed run (`--auto`: tests, benchmarks) starts the same
        // every time: it reads no session, writes none, and is not asked
        // on quit.
        interactive: automation_cmds.is_empty(),
    };
    let mut app = open_app(repo_path, &opening, !fresh, previous_session);
    app.debug_log.stream = stream;
    // After the settings of this start are read (and seeded), off the
    // thread that draws: the start does not wait for it.
    if opening.interactive {
        std::thread::spawn(settings::prune_gone_repos);
    }
    if let Some(perf) = perf.as_deref_mut() {
        perf.mark_app_init(app_init_started.elapsed());
        record_app_stats(&mut app, Some(perf));
    }

    // A signal only sets this flag. The event loop sees it and leaves
    // through the normal restore; the watchdog acts on it when the loop
    // is stuck.
    let shutdown_requested = Arc::new(AtomicBool::new(false));
    for signal in [
        SIGINT,
        SIGTERM,
        // Windows has neither.
        #[cfg(unix)]
        SIGQUIT,
        #[cfg(unix)]
        SIGHUP,
    ] {
        signal_flag::register(signal, shutdown_requested.clone())?;
    }

    // A panic anywhere (draw, input, worker join) must not strand the
    // terminal in raw mode + alt screen + mouse capture. Restore first, then
    // let the default hook print the panic normally.
    let default_panic = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let mut stdout = io::stdout();
        disable_keyboard_enhancement(&mut stdout);
        restore_title(&mut stdout);
        let _ = execute!(
            stdout,
            LeaveAlternateScreen,
            DisableMouseCapture,
            DisableBracketedPaste,
            Show
        );
        let _ = stdout.flush();
        default_panic(info);
    }));

    // Before the first question to the terminal: that one already reads
    // from it, and a terminal can be gone by then.
    spawn_terminal_watch(shutdown_requested.clone());

    let terminal_init_started = Instant::now();
    raw_mode_on()?;
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste
    )?;
    // Not in a replayed session (`--auto`): those run headless (tests,
    // benchmarks), and the question below waits two seconds for a terminal
    // that is not there to answer.
    if automation_cmds.is_empty() {
        enable_keyboard_enhancement(&mut stdout);
    }
    set_title(&mut stdout, &app.repo_name);
    // 512 KiB buffer: large enough that a frame normally leaves in one
    // write (see `Tui`).
    let backend = CrosstermBackend::new(io::BufWriter::with_capacity(1 << 19, stdout));
    let mut terminal = Terminal::new(backend)?;
    // From here on an early return (`?`) still gives the terminal back:
    // the guard does it when dropped.
    let restore_guard = TerminalRestoreGuard::new();
    if let Some(perf) = perf.as_deref_mut() {
        perf.mark_terminal_init(terminal_init_started.elapsed());
    }

    // The loop stores the milliseconds since `watchdog_epoch` in
    // `heartbeat` on every turn; the watchdog compares that with the clock.
    let watchdog_epoch = Instant::now();
    let heartbeat = Arc::new(AtomicU64::new(0));
    spawn_hang_watchdog(
        heartbeat.clone(),
        watchdog_epoch,
        shutdown_requested.clone(),
    );

    let result = event_loop(
        &mut terminal,
        &mut app,
        &opening,
        automation_delay,
        automation_cmds,
        trace_rx,
        &shutdown_requested,
        &heartbeat,
        watchdog_epoch,
        perf.as_deref_mut(),
    );

    // Terminal first: what is printed after this (the `--stats` report, an
    // error) must land on the normal screen.
    let terminal_restore_started = Instant::now();
    Stage::Restore.enter();
    // A terminal that is gone cannot be given back: that is no reason to
    // lose the session and the settings saved below.
    let gone = terminal_gone();
    let restored = restore_guard.restore(&mut terminal);
    if !gone {
        restored?;
    }
    Stage::Save.enter();
    close_app(&mut app);
    app.stream_events(true);
    if let Some(stream) = app.debug_log.stream.take() {
        stream.finish();
    }
    Stage::End.enter();
    tracing::info!(
        "{} v{} exiting",
        env!("CARGO_BIN_NAME"),
        env!("CARGO_PKG_VERSION")
    );
    // Dropping the guard flushes the non-blocking writer — the exiting line
    // must be on disk before the process ends.
    drop(tracing_guard);
    if let Some(perf) = perf {
        perf.mark_terminal_restore(terminal_restore_started.elapsed());
        // `print!` panics when it cannot write.
        if !gone {
            print!("{}", perf.report());
        }
    }
    // The loop may have ended on a failed draw: with the terminal gone
    // that is the normal end, not an error to report.
    if gone {
        // Dropped, ratatui would try to show the cursor and report the
        // failure with `eprintln!`, which panics on a terminal that is
        // gone. Everything is saved: the process just ends.
        std::mem::forget(terminal);
        return Ok(());
    }

    result
}

/// What every repository of one run is opened with: the command line's
/// switches that hold for all of them, and where the keys come from.
struct Opening {
    /// `--yes`.
    yes: bool,
    /// `--save-local-settings`.
    save_local_settings: bool,
    /// Keys come from a person, not from `--auto`.
    interactive: bool,
}

/// Open the repository at `repo_path`: at the start, and when the
/// Repositories view switches to another one. `restore`: put its last
/// session back (`previous`: the one a conflict replaced instead).
fn open_app(repo_path: PathBuf, opening: &Opening, restore: bool, previous: bool) -> app::App {
    let interactive = opening.interactive;
    let mut app = app::App::new(repo_path, opening.yes);
    app.settings.save_local |= opening.save_local_settings;
    if git::repo_root(&app.repo_path).is_err() {
        // No session to restore, and none is saved for such a folder.
        app.start_without_repository();
    } else if interactive && app.settings.resolved.restore_session != Some(false) {
        app.begin_session(restore, previous);
        // `--no-save`: restored, but no session of this run to save, so
        // nothing is asked about another ghh's session either.
        if !settings::saving() {
            app.session_guard = None;
        }
    }
    app.interactive = interactive;
    app.apply_image_preview();
    app.load_input_history();
    app.confirm_quit = interactive && app.settings.resolved.confirm_quit == Some(true);
    app.nav.yes_preselected = app.settings.resolved.advanced_git_user == Some(true);
    // On top of the list of the Repositories view. Not in a replayed
    // run: the scratch repositories of tests do not belong there.
    if interactive
        && settings::saving()
        && let Ok(root) = git::repo_root(&app.repo_path)
        && let Err(error) = recent::put_on_top(&app.repos_file, &root.to_string_lossy(), recent::now())
    {
        tracing::warn!("list of repositories not written: {error}");
    }
    app
}

/// Close a repository: on quit, and before the Repositories view opens
/// another one. Everything a repository keeps from one run to the next
/// is written here, so a switch cannot leave out a step of the quit.
fn close_app(app: &mut app::App) {
    app.save_settings();
    // A session is kept when the start began one (`open_app`). It is not
    // written over a session another ghh saved in between, unless the
    // user said so (or the setting does).
    if app.session_guard.is_some() {
        app.save_session_guarded();
    }
    // A session-only undo journal ends here, with its hidden refs.
    let repo_path = app.repo_path.clone();
    app.undo.end_session(&repo_path);
}

/// The Repositories view asked for another repository: this one is
/// closed and the other takes its place in `app`. The terminal stays as
/// it is; the caller clears the screen. False: nothing was asked for.
fn switch_repository(app: &mut app::App, opening: &Opening) -> bool {
    let Some(root) = app.switch_request.take() else {
        return false;
    };
    tracing::info!("switching to repository {}", root.display());
    let started = Instant::now();
    let from_name = std::mem::take(&mut app.repo_name);
    let from_path = (git::repo_root(&app.repo_path))
        .unwrap_or_else(|_| app.repo_path.clone())
        .to_string_lossy()
        .into_owned();
    // The shell of this repository lives on for when it is opened again
    // (`features::shell`): taken out before the old `App` goes.
    let mut shells = std::mem::take(&mut app.shell);
    shells.leave(std::path::PathBuf::from(&from_path));
    close_app(app);
    app.stream_events(true);
    let stream = app.debug_log.stream.take();
    let closed = started.elapsed();
    *app = open_app(root, opening, true, false);
    app.debug_log.stream = stream;
    shells.enter(&git::repo_root(&app.repo_path).unwrap_or_else(|_| app.repo_path.clone()));
    app.shell = shells;
    // Said in a popup. Not in a replayed run: its keys are for the views.
    if opening.interactive {
        app.switched_notice = Some(app::features::repos::SwitchedNotice {
            from_name,
            from_path,
            to_path: app.repo_path.to_string_lossy().into_owned(),
            branch: git::repo_glance(&app.repo_path).map(|(head, _)| head),
        });
    }
    // Until the first frame can be drawn; the history loads beside it.
    tracing::info!("repository switched in {:?} (closing the old one: {closed:?})", started.elapsed());
    true
}

/// Which ghh this is, as the first line of the debug log and the log file.
fn log_startup() {
    let app = settings::AppInfo::current();
    tracing::info!(
        "{} v{} starting (build {} {})",
        app.name,
        app.version,
        app.build_hash,
        app.build_date
    );
}

/// Replays the `--auto` commands first, then runs the interactive loop
/// until a quit key or a shutdown signal. A replay that does not quit
/// goes on into the interactive loop. One turn: take in the traces,
/// finish background loads, draw, then wait up to 50 ms for input.
// Main-loop plumbing: the args are the loop's whole world; a struct would
// only rename them.
#[allow(clippy::too_many_arguments)]
fn event_loop(
    terminal: &mut Tui,
    app: &mut app::App,
    opening: &Opening,
    automation_delay: u64,
    automation_cmds: Vec<AutomationCommand>,
    trace_rx: std::sync::mpsc::Receiver<tracer::ForwardedTrace>,
    shutdown_requested: &Arc<AtomicBool>,
    heartbeat: &AtomicU64,
    watchdog_epoch: Instant,
    mut perf: Option<&mut stats::StatsCollector>,
) -> Result<()> {
    // ── replay automation commands ───────────────────────────────────────────
    let mut current_delay = automation_delay;
    for cmd in automation_cmds {
        heartbeat.store(
            watchdog_epoch.elapsed().as_millis() as u64,
            Ordering::Relaxed,
        );
        if shutdown_requested.load(Ordering::Relaxed) || terminal_gone() {
            return Ok(());
        }
        if switch_repository(app, opening) {
            set_title(terminal.backend_mut(), &app.repo_name);
            terminal.clear()?;
        }
        let drain_started = Instant::now();
        drain_tracing_events(app, &trace_rx);
        if let Some(perf) = perf.as_deref_mut() {
            perf.record_drain_traces(drain_started.elapsed());
        }
        app.maybe_finish_history_load();
        app.poll_shell();
        draw(terminal, app, perf.as_deref_mut())?;
        let automation_started = Instant::now();
        match cmd {
            AutomationCommand::KeyPress(key) => {
                let handle_started = Instant::now();
                let should_quit = app.process_key(key);
                if let Some(perf) = perf.as_deref_mut() {
                    let elapsed = handle_started.elapsed();
                    perf.record_key_handle(elapsed);
                    if let Some(action) = app.take_perf_action() {
                        perf.record_custom(action, elapsed);
                    }
                    record_app_stats(app, Some(perf));
                }
                if should_quit {
                    if let Some(perf) = perf.as_deref_mut() {
                        perf.record_automation_step(automation_started.elapsed());
                    }
                    return Ok(());
                }
                // With a delay, the result of the key is drawn before the
                // pause, so a person (or a recording) sees each step.
                if current_delay > 0 {
                    draw(terminal, app, perf.as_deref_mut())?;
                    let sleep_started = Instant::now();
                    std::thread::sleep(std::time::Duration::from_millis(current_delay));
                    if let Some(perf) = perf.as_deref_mut() {
                        perf.record_sleep(sleep_started.elapsed());
                    }
                }
            }
            AutomationCommand::Sleep(ms) => {
                let sleep_started = Instant::now();
                std::thread::sleep(std::time::Duration::from_millis(ms));
                if let Some(perf) = perf.as_deref_mut() {
                    perf.record_sleep(sleep_started.elapsed());
                }
            }
            AutomationCommand::KeyPressDelay(ms) => {
                current_delay = ms;
            }
        }
        if let Some(perf) = perf.as_deref_mut() {
            perf.record_automation_step(automation_started.elapsed());
        }
    }

    // ── interactive loop ────────────────────────────────────────────────────
    let mut was_popup_visible = false;
    // True at the start: keys typed during the question to the terminal.
    let mut more_input = true;
    let mut asked_with_time = Instant::now();
    'main_loop: loop {
        Stage::Turn.enter();
        heartbeat.store(
            watchdog_epoch.elapsed().as_millis() as u64,
            Ordering::Relaxed,
        );
        // A closed terminal ends the loop like a signal: see `terminal_gone`.
        if shutdown_requested.load(Ordering::Relaxed) || terminal_gone() {
            break;
        }
        // "Open in editor" of a file menu: the editor has the terminal
        // until it ends, then everything is drawn again.
        if let Some((editor, file)) = app.editor_request.take() {
            if let Err(error) = run_editor(terminal, &editor, &file, heartbeat, watchdog_epoch) {
                app.status_message = Some(format!("Editor ({editor}) did not run: {error}"));
            }
            app.force_redraw = true;
        }
        // Enter in the Repositories view: another repository from here on.
        if switch_repository(app, opening) {
            set_title(terminal.backend_mut(), &app.repo_name);
            app.force_redraw = true;
        }
        // Full repaint on Ctrl+L or when a popup/dim-overlay closes: the diff
        // renderer trusts the terminal to hold exactly the previous frame, but
        // macOS Terminal.app can drop attribute runs under the huge bursts an
        // overlay toggle emits, leaving stale dim/bright cells behind.
        let popup_open = app.popup_visible();
        if std::mem::take(&mut app.force_redraw) || (was_popup_visible && !popup_open) {
            terminal.clear()?;
        }
        was_popup_visible = popup_open;
        // Stall gauge: everything between here and the input poll is the
        // compute part of one loop turn — the number the whole perf effort
        // moves. max_ms in the report is the worst UI stall of the session.
        let compute_started = Instant::now();
        if let Some(perf) = perf.as_deref_mut() {
            perf.bump_loop_iteration();
        }
        let drain_started = Instant::now();
        drain_tracing_events(app, &trace_rx);
        if let Some(perf) = perf.as_deref_mut() {
            perf.record_drain_traces(drain_started.elapsed());
        }
        app.maybe_finish_history_load();
        app.poll_shell();
        app.maybe_load_selected_stats();
        Stage::Draw.enter();
        draw(terminal, app, perf.as_deref_mut())?;
        Stage::Turn.enter();

        if let Some(perf) = perf.as_deref_mut() {
            let compute = compute_started.elapsed();
            perf.record_custom("loop.compute", compute);
            if compute.as_millis() > 50 {
                perf.record_custom("loop.stall_over_50ms", compute);
            }
        }
        // Wait at most 50 ms: without input the loop still turns, so
        // traces and a finished background load show up.
        // The wait is ghh's own where it can be (`wait_on_terminal`);
        // crossterm is then only asked what has already arrived — input,
        // or a new size of the window.
        let poll_started = Instant::now();
        // Shorter while the shell of `!` is typed into or prints.
        let wait = app.loop_wait();
        Stage::Wait.enter();
        let waited = wait_on_terminal(wait);
        Stage::Input.enter();
        let has_event = match waited {
            TerminalWait::Gone => break,
            // Nothing came: crossterm is asked without time, for what it
            // already holds. `INPUT_ASK` would cost its whole millisecond
            // of processor time on every turn (see there). But without time
            // crossterm does not hand over what its parser holds, and an
            // ask with time can end with "nothing" too early when the thread
            // had to wait for the processor: so once per `INPUT_ASK_AGAIN`
            // the ask is with time, or such input would stay there until
            // the next key.
            TerminalWait::There if !more_input && asked_with_time.elapsed() < INPUT_ASK_AGAIN => {
                event::poll(std::time::Duration::ZERO)?
            }
            TerminalWait::Input | TerminalWait::There => {
                asked_with_time = Instant::now();
                event::poll(INPUT_ASK)?
            }
            TerminalWait::NotWatched => event::poll(std::time::Duration::from_millis(u64::from(wait)))?,
        };
        // After input there may be more of it inside crossterm (a batch
        // that was cut short): the next turn asks with time.
        more_input = has_event;
        if let Some(perf) = perf.as_deref_mut() {
            perf.record_poll(poll_started.elapsed());
        }
        if has_event {
            // Drain every event the terminal already has buffered before drawing
            // again: a single wheel flick or a key repeat emits a burst, and one
            // full redraw per event turns that burst into visible scroll lag.
            let mut handled = 0usize;
            loop {
                if terminal_gone() {
                    break 'main_loop;
                }
                let read_started = Instant::now();
                let event = event::read()?;
                if let Some(perf) = perf.as_deref_mut() {
                    perf.record_read(read_started.elapsed());
                }
                match event {
                    // Windows tells of the release of a key too, where the
                    // other systems tell of it only when asked: one press
                    // is one key.
                    Event::Key(key) if key.kind == event::KeyEventKind::Release => {}
                    Event::Key(key) => {
                        let handle_started = Instant::now();
                        let should_quit = app.process_key(key);
                        if let Some(perf) = perf.as_deref_mut() {
                            let elapsed = handle_started.elapsed();
                            perf.record_key_handle(elapsed);
                            if let Some(action) = app.take_perf_action() {
                                perf.record_custom(action, elapsed);
                            }
                            record_app_stats(app, Some(perf));
                        }
                        if should_quit {
                            break 'main_loop;
                        }
                        // `--auto-delay` applies to typed keys too: draw
                        // the result, pause, and handle one key per turn.
                        if automation_delay > 0 {
                            draw(terminal, app, perf.as_deref_mut())?;
                            let sleep_started = Instant::now();
                            std::thread::sleep(std::time::Duration::from_millis(automation_delay));
                            if let Some(perf) = perf.as_deref_mut() {
                                perf.record_sleep(sleep_started.elapsed());
                            }
                            break;
                        }
                    }
                    Event::Mouse(mouse) => {
                        let handle_started = Instant::now();
                        app.handle_mouse(mouse);
                        if let Some(perf) = perf.as_deref_mut() {
                            perf.record_mouse_handle(handle_started.elapsed());
                            record_app_stats(app, Some(perf));
                        }
                    }
                    Event::Paste(text) => {
                        let handle_started = Instant::now();
                        app.handle_paste(text);
                        if let Some(perf) = perf.as_deref_mut() {
                            perf.record_paste_handle(handle_started.elapsed());
                            record_app_stats(app, Some(perf));
                        }
                    }
                    _ => {}
                }
                handled += 1;
                // Cap the batch so a held key can never starve the redraw.
                if handled >= MAX_EVENT_BATCH
                    || terminal_gone()
                    || !event::poll(INPUT_ASK)?
                {
                    break;
                }
            }
        }
    }
    Ok(())
}

/// Gives the terminal to the user's editor with `file` and takes it back
/// when the editor ends. `editor` is a command line (`$VISUAL` /
/// `$EDITOR`: `vim`, `code --wait`), run by the shell as git runs it.
///
/// While it runs the heartbeat is kept alive: the hang watchdog reads
/// the keys of a silent main loop, and those are the editor's now.
fn run_editor(
    terminal: &mut Tui,
    editor: &str,
    file: &std::path::Path,
    heartbeat: &AtomicU64,
    watchdog_epoch: Instant,
) -> Result<()> {
    let enhanced = KEYBOARD_ENHANCED.load(Ordering::Relaxed);
    disable_raw_mode()?;
    let out = terminal.backend_mut();
    disable_keyboard_enhancement(out);
    execute!(out, LeaveAlternateScreen, DisableMouseCapture, DisableBracketedPaste, Show)?;
    out.flush()?;
    #[cfg(unix)]
    let mut command = {
        let mut shell = std::process::Command::new("sh");
        shell.arg("-c").arg(format!("{editor} \"$1\"")).arg("sh").arg(file);
        shell
    };
    #[cfg(not(unix))]
    let mut command = {
        let mut words = editor.split_whitespace();
        let mut program = std::process::Command::new(words.next().unwrap_or(editor));
        program.args(words).arg(file);
        program
    };
    let ran = command.spawn().and_then(|mut child| {
        loop {
            heartbeat.store(watchdog_epoch.elapsed().as_millis() as u64, Ordering::Relaxed);
            if child.try_wait()?.is_some() {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    });
    // The terminal comes back whether the editor ran or not.
    raw_mode_on()?;
    let out = terminal.backend_mut();
    execute!(out, EnterAlternateScreen, EnableMouseCapture, EnableBracketedPaste)?;
    if enhanced {
        enable_keyboard_enhancement(out);
    }
    terminal.clear()?;
    Ok(ran?)
}

/// The terminal ghh runs on is gone: its window or tab was closed, the
/// tmux pane killed, the ssh connection dropped.
///
/// Asked before every wait for input. The input library (crossterm) is
/// not to be handed a closed terminal: `event::read` takes "end of input"
/// for "nothing yet" and reads again without end, a whole processor core
/// for as long as the process lives. `event::poll` comes back when its
/// time is over ([`INPUT_ASK`]), so a terminal that closes right after
/// this was asked costs one turn of the loop, not the process.
fn terminal_gone() -> bool {
    wait_on_terminal(0) == TerminalWait::Gone
}

/// Raw mode, with reads of the terminal that never wait.
///
/// crossterm's reader reads again after input that is not yet a whole
/// event (the first half of an escape sequence: what Alt+[ sends), and in
/// plain raw mode that read waits for the next byte: the main thread
/// stood still there, no draw, no answer to a signal. With VMIN = 0 the
/// read comes back with nothing and the reader's own time limit works.
/// It is a setting of the terminal like raw mode itself:
/// `disable_raw_mode` takes it back with the rest.
fn raw_mode_on() -> io::Result<()> {
    enable_raw_mode()?;
    #[cfg(unix)]
    {
        use rustix::termios::{OptionalActions, SpecialCodeIndex, tcgetattr, tcsetattr};
        use std::os::fd::AsFd;
        // The terminal crossterm reads: standard input, or `/dev/tty` when
        // that is not a terminal (`ghh </dev/null`).
        let stdin = io::stdin();
        let other = (!io::IsTerminal::is_terminal(&stdin)).then(|| std::fs::File::open("/dev/tty")).transpose()?;
        let terminal = other.as_ref().map_or(stdin.as_fd(), |file| file.as_fd());
        let mut mode = tcgetattr(terminal)?;
        mode.special_codes[SpecialCodeIndex::VMIN] = 0;
        mode.special_codes[SpecialCodeIndex::VTIME] = 0;
        tcsetattr(terminal, OptionalActions::Now, &mode)?;
    }
    Ok(())
}

/// How long crossterm gets to hand over input that has already arrived.
/// Not zero: its reader (`use-dev-tty`, see `Cargo.toml`) does not look at
/// the terminal then. Asked only when input waits: on Linux the reader
/// does not sleep through a time under a millisecond, it spins.
const INPUT_ASK: std::time::Duration = std::time::Duration::from_millis(1);

/// How long the loop without input asks crossterm with no time before it
/// asks with [`INPUT_ASK`] once: the longest that input held by crossterm's
/// parser can stay unseen.
const INPUT_ASK_AGAIN: std::time::Duration = std::time::Duration::from_secs(1);

/// What [`wait_on_terminal`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
// Where the terminal is not watched nothing makes `Input` and `There`; the
// main loop is the same everywhere and names them.
#[cfg_attr(not(unix), allow(dead_code))]
enum TerminalWait {
    /// The terminal is gone.
    Gone,
    /// It is there and input is waiting.
    Input,
    /// It is there; the wait ended on a signal or the time.
    There,
    /// Input is no terminal (a file, /dev/null), or this is no Unix:
    /// nothing was waited for, the caller waits in crossterm.
    NotWatched,
}

/// Waits up to `millis` for input from the terminal and says whether the
/// terminal is still there. The main loop waits here, not in crossterm,
/// so a terminal that goes away during the wait is seen by ghh first.
#[cfg(unix)]
fn wait_on_terminal(millis: u16) -> TerminalWait {
    // Input that is no terminal is not what crossterm reads: it opens
    // /dev/tty then.
    static INPUT_IS_A_TERMINAL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // SAFETY: isatty and poll are called with a valid descriptor number
    // and a pointer to one pollfd that lives on this stack frame.
    if !*INPUT_IS_A_TERMINAL.get_or_init(|| unsafe { libc::isatty(libc::STDIN_FILENO) } == 1) {
        return TerminalWait::NotWatched;
    }
    let mut stdin = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    let ready = unsafe { libc::poll(&mut stdin, 1, i32::from(millis)) };
    if ready <= 0 {
        TerminalWait::There
    } else if stdin.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
        TerminalWait::Gone
    } else {
        TerminalWait::Input
    }
}

/// Elsewhere a closed console ends the process by itself.
#[cfg(not(unix))]
fn wait_on_terminal(_millis: u16) -> TerminalWait {
    TerminalWait::NotWatched
}

/// How often the terminal is looked at by [`spawn_terminal_watch`].
const TERMINAL_WATCH_MS: u64 = 500;
/// How long the main loop gets to leave by itself (and save the session)
/// once the terminal is gone, before the process is ended from outside it.
const TERMINAL_GONE_GRACE_MS: u64 = 3_000;

/// How long the log's thread gets to write the line of a forced exit.
const FORCED_EXIT_LOG_MS: u64 = 200;

/// The last resort against a ghh that outlives its terminal: a thread
/// that looks at the terminal twice a second. When it is gone it asks the
/// main loop to leave, as a signal would, and after a short grace ends
/// the process itself, without touching the terminal — whatever the main
/// thread is stuck in by then (see [`terminal_gone`]).
fn spawn_terminal_watch(shutdown_requested: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(std::time::Duration::from_millis(TERMINAL_WATCH_MS));
            if terminal_gone() {
                shutdown_requested.store(true, Ordering::Relaxed);
                std::thread::sleep(std::time::Duration::from_millis(TERMINAL_GONE_GRACE_MS));
                exit_without_terminal("the terminal is gone and the main thread did not leave in time");
            }
        }
    });
}

/// Ends the process: nothing is written to the terminal and no exit
/// handler runs, so it cannot wait on anything. 129 is what a shell
/// reports for a process ended by a hang-up.
///
/// The log gets `reason` and where the main thread is. The log is written
/// by a thread of its own: it gets a moment for that line.
fn exit_without_terminal(reason: &str) -> ! {
    tracing::error!("forced exit: {reason}; the main thread is in {}", Stage::now());
    std::thread::sleep(std::time::Duration::from_millis(FORCED_EXIT_LOG_MS));
    #[cfg(unix)]
    // SAFETY: `_exit` takes no pointers and does not return.
    unsafe {
        libc::_exit(129)
    }
    #[cfg(not(unix))]
    std::process::exit(129)
}

/// Escape hatch for a stuck UI thread: while the main loop is silent for
/// [`HANG_THRESHOLD_MS`], an external shutdown signal or a buffered q/Ctrl+C
/// keypress force-restores the terminal and exits. Never touches input while
/// the main loop is healthy. Other keys typed at a frozen UI are dropped.
/// After [`HANG_SELF_EXIT_MS`] of silence it exits without being asked.
fn spawn_hang_watchdog(
    heartbeat: Arc<AtomicU64>,
    epoch: Instant,
    shutdown_requested: Arc<AtomicBool>,
) {
    std::thread::spawn(move || {
        let stale = |heartbeat: &AtomicU64| {
            (epoch.elapsed().as_millis() as u64).saturating_sub(heartbeat.load(Ordering::Relaxed))
                >= HANG_THRESHOLD_MS
        };
        let silent_for = |heartbeat: &AtomicU64| {
            (epoch.elapsed().as_millis() as u64).saturating_sub(heartbeat.load(Ordering::Relaxed))
        };
        loop {
            std::thread::sleep(std::time::Duration::from_millis(250));
            if !stale(&heartbeat) {
                continue;
            }
            if shutdown_requested.load(Ordering::Relaxed) {
                force_restore_and_exit("shutdown signal while UI thread is unresponsive");
            }
            if silent_for(&heartbeat) >= HANG_SELF_EXIT_MS {
                force_restore_and_exit("UI thread stalled for 5 minutes — self-exit");
            }
            // The stuck main loop is not reading input, so keystrokes queue in
            // the terminal buffer; drain them looking for a quit key. The
            // staleness re-check keeps this off the main loop's input once it
            // resumes (crossterm serializes concurrent readers internally).
            while stale(&heartbeat)
                && !terminal_gone()
                && event::poll(INPUT_ASK).unwrap_or(false)
            {
                match event::read() {
                    Ok(Event::Key(key)) => {
                        let ctrl_c = key.modifiers.contains(event::KeyModifiers::CONTROL)
                            && key.code == event::KeyCode::Char('c');
                        if ctrl_c || key.code == event::KeyCode::Char('q') {
                            force_restore_and_exit("quit key while UI thread is unresponsive");
                        }
                    }
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
        }
    });
}

/// True while the kitty keyboard protocol is on; every exit path (normal,
/// panic, hang watchdog, guard drop) turns it off through
/// [`disable_keyboard_enhancement`], or the shell would get escape codes
/// for Esc and Ctrl keys.
static KEYBOARD_ENHANCED: AtomicBool = AtomicBool::new(false);

/// Ask the terminal to report modified keys unambiguously, when it can:
/// only then are Ctrl+Shift+Enter (message editor) and Shift+Enter (the
/// `\` drill into a merge) different from Enter. A terminal without the protocol is left
/// alone. The support
/// question is answered at once by a real terminal; crossterm gives up
/// after two seconds when nothing answers.
fn enable_keyboard_enhancement(out: &mut impl Write) {
    if !crossterm::terminal::supports_keyboard_enhancement().unwrap_or(false) {
        return;
    }
    let flags = KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES;
    if execute!(out, PushKeyboardEnhancementFlags(flags)).is_ok() {
        KEYBOARD_ENHANCED.store(true, Ordering::Relaxed);
    }
}

/// This run put its own title on the terminal's window or tab.
static TITLE_SET: AtomicBool = AtomicBool::new(false);

/// The title of the terminal's window or tab: `ghh — <repository>`. The
/// first call asks the terminal to remember the title it had (xterm's
/// title stack, `CSI 22 ; 0 t`); a terminal without one ignores that.
fn set_title(out: &mut impl Write, repo_name: &str) {
    if !TITLE_SET.swap(true, Ordering::Relaxed) {
        let _ = out.write_all(b"\x1b[22;0t");
    }
    // A control character would end the title early or start another
    // sequence: a folder may be named anything.
    let name: String = repo_name.chars().filter(|c| !c.is_control()).collect();
    let _ = execute!(out, crossterm::terminal::SetTitle(format!("ghh \u{2014} {name}")));
}

/// The title the terminal had before `set_title` (`CSI 23 ; 0 t`). Every
/// exit path calls it; a second call does nothing. A terminal without a
/// title stack keeps `ghh — <repository>` until the shell sets its own.
fn restore_title(out: &mut impl Write) {
    if TITLE_SET.swap(false, Ordering::Relaxed) {
        let _ = out.write_all(b"\x1b[23;0t");
    }
}

/// Turns the protocol off if this run turned it on. Every exit path calls
/// it; a second call does nothing.
fn disable_keyboard_enhancement(out: &mut impl Write) {
    if KEYBOARD_ENHANCED.swap(false, Ordering::Relaxed) {
        let _ = execute!(out, PopKeyboardEnhancementFlags);
    }
}

/// Restore the terminal from raw/alternate-screen mode and exit immediately.
/// Used only by the hang watchdog, where the normal restore path is stuck.
fn force_restore_and_exit(reason: &str) -> ! {
    if terminal_gone() {
        exit_without_terminal(reason);
    }
    tracing::error!("forced exit: {reason}; the main thread is in {}", Stage::now());
    let _ = disable_raw_mode();
    let mut stdout = io::stdout();
    disable_keyboard_enhancement(&mut stdout);
    restore_title(&mut stdout);
    let _ = execute!(
        stdout,
        LeaveAlternateScreen,
        DisableMouseCapture,
        DisableBracketedPaste,
        Show
    );
    let _ = stdout.flush();
    // Not `eprintln!`: it panics when it cannot write, and this thread
    // would end without the process.
    let _ = writeln!(io::stderr(), "ghh: force exit — {reason}.");
    // `exit` does not flush the log: its thread gets a moment for the
    // line above.
    std::thread::sleep(std::time::Duration::from_millis(FORCED_EXIT_LOG_MS));
    std::process::exit(130);
}

/// Hands the timings the app gathered since the last call to the debug log
/// and, with `--stats`, to the collector, which gets the commit counts too.
fn record_app_stats(app: &mut app::App, mut stats: Option<&mut stats::StatsCollector>) {
    if let Some(stats) = stats.as_deref_mut() {
        stats.mark_commit_counts(app.commits.len(), app.visible.len());
    }
    for (name, duration) in app.drain_perf_metrics() {
        app.log_timing(name, duration);
        if let Some(stats) = stats.as_deref_mut() {
            stats.record_custom(name, duration);
        }
    }
}

/// Draws one frame. What the app has to say by then (timings, messages) is
/// logged before, how long the frame took after.
fn draw(terminal: &mut Tui, app: &mut app::App, mut perf: Option<&mut stats::StatsCollector>) -> Result<()> {
    record_app_stats(app, perf.as_deref_mut());
    app.log_reading();
    app.log_status();
    let screen = app.current_screen();
    let started = Instant::now();
    terminal.draw(|f| ui::render(f, app))?;
    let took = started.elapsed();
    app.event_bus.frame_drawn(&screen, took);
    app.stream_events(false);
    if let Some(perf) = perf {
        perf.record_draw(screen, took);
        record_app_stats(app, Some(perf));
    }
    Ok(())
}

/// Gives the terminal back exactly once: raw mode off, the normal screen,
/// mouse and paste reporting off, cursor shown. `restore` is the normal
/// way out; dropping the guard does the same when an error returns early.
struct TerminalRestoreGuard {
    /// False once the terminal was given back, so it is not done twice.
    active: Cell<bool>,
}

impl TerminalRestoreGuard {
    fn new() -> Self {
        Self {
            active: Cell::new(true),
        }
    }

    /// The normal way out: a failure is reported. A second call does nothing.
    fn restore(&self, terminal: &mut Tui) -> Result<()> {
        if !self.active.replace(false) {
            return Ok(());
        }
        disable_raw_mode()?;
        disable_keyboard_enhancement(terminal.backend_mut());
        restore_title(terminal.backend_mut());
        execute!(
            terminal.backend_mut(),
            LeaveAlternateScreen,
            DisableMouseCapture,
            DisableBracketedPaste,
            Show
        )?;
        terminal.show_cursor()?;
        Ok(())
    }
}

impl Drop for TerminalRestoreGuard {
    fn drop(&mut self) {
        if !self.active.replace(false) {
            return;
        }
        // Same steps as `restore`, errors ignored: this runs on an early
        // return, where there is nothing better to do with them.
        let _ = disable_raw_mode();
        let mut stdout = io::stdout();
        disable_keyboard_enhancement(&mut stdout);
        restore_title(&mut stdout);
        let _ = execute!(
            stdout,
            LeaveAlternateScreen,
            DisableMouseCapture,
            DisableBracketedPaste,
            Show
        );
        let _ = stdout.flush();
    }
}

/// Effective file log level (default INFO). The `debug` setting is the
/// verbosity CAP: one knob to quiet everything, while `logs.log_level` can
/// only restrict further per repo, never exceed the cap.
fn file_trace_level(
    debug_cap: Option<events::TraceLevel>,
    file_level: Option<events::TraceLevel>,
) -> events::TraceLevel {
    let cap = debug_cap.unwrap_or(events::TraceLevel::Info);
    // Levels are ordered from Trace (most) to Error (least): `max` is the
    // quieter of the two.
    file_level.unwrap_or(cap).max(cap)
}

/// Map the settings level onto a tracing-subscriber filter for the log file.
fn level_filter_of(level: events::TraceLevel) -> tracing_subscriber::filter::LevelFilter {
    use events::TraceLevel;
    use tracing_subscriber::filter::LevelFilter;
    match level {
        TraceLevel::Trace => LevelFilter::TRACE,
        TraceLevel::Debug => LevelFilter::DEBUG,
        TraceLevel::Info => LevelFilter::INFO,
        TraceLevel::Warn => LevelFilter::WARN,
        TraceLevel::Error => LevelFilter::ERROR,
    }
}

/// Map a forwarded tracing level string onto the EventBus level.
fn forwarded_trace_level(level: &str) -> events::TraceLevel {
    use events::TraceLevel;
    match level {
        "TRACE" => TraceLevel::Trace,
        "INFO" => TraceLevel::Info,
        "WARN" => TraceLevel::Warn,
        "ERROR" => TraceLevel::Error,
        _ => TraceLevel::Debug,
    }
}

/// Drain the tracing channel and push each forwarded event into the EventBus.
fn drain_tracing_events(
    app: &mut app::App,
    rx: &std::sync::mpsc::Receiver<tracer::ForwardedTrace>,
) {
    use events::{AppEvent, EventTime};
    while let Ok(t) = rx.try_recv() {
        let level = forwarded_trace_level(&t.level);
        let msg = if t.target.is_empty() {
            t.message
        } else {
            // The module without its path: the log file has the whole one.
            format!("[{}] {}", t.target.rsplit("::").next().unwrap_or_default(), t.message)
        };
        app.event_bus.emit(AppEvent::Trace {
            level,
            msg,
            at: EventTime::now(),
        });
    }
}

#[cfg(test)]
mod trace_pipeline_tests {
    use super::{file_trace_level, forwarded_trace_level};
    use crate::events::TraceLevel;

    /// debug caps verbosity for the file; logs.log_level restricts further
    /// but never exceeds the cap. Defaults land on INFO.
    #[test]
    fn debug_setting_caps_file_level() {
        assert_eq!(file_trace_level(None, None), TraceLevel::Info);
        // File may be quieter than the cap…
        assert_eq!(
            file_trace_level(Some(TraceLevel::Info), Some(TraceLevel::Warn)),
            TraceLevel::Warn
        );
        // …but never louder.
        assert_eq!(
            file_trace_level(Some(TraceLevel::Info), Some(TraceLevel::Trace)),
            TraceLevel::Info
        );
        // No file override: cap applies directly.
        assert_eq!(
            file_trace_level(Some(TraceLevel::Error), None),
            TraceLevel::Error
        );
        // Cap opened up: file may follow.
        assert_eq!(
            file_trace_level(Some(TraceLevel::Trace), Some(TraceLevel::Debug)),
            TraceLevel::Debug
        );
    }

    /// Every string the tracer forwards lands on the right bus level; the
    /// unknown fallback goes to Debug.
    #[test]
    fn forwarded_levels_map_one_to_one() {
        assert_eq!(forwarded_trace_level("TRACE"), TraceLevel::Trace);
        assert_eq!(forwarded_trace_level("DEBUG"), TraceLevel::Debug);
        assert_eq!(forwarded_trace_level("INFO"), TraceLevel::Info);
        assert_eq!(forwarded_trace_level("WARN"), TraceLevel::Warn);
        assert_eq!(forwarded_trace_level("ERROR"), TraceLevel::Error);
        assert_eq!(forwarded_trace_level("whatever"), TraceLevel::Debug);
    }
}

#[cfg(test)]
mod switch_tests {
    use super::{Opening, open_app, switch_repository};
    use crate::app::features::session::Session;
    use crate::git::refs::testing::repo;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    /// Started in a folder inside the repository: the repository at its
    /// root, with its name and the branch labels of the commit list
    /// (they were missing: the labels were read from the folder given).
    #[test]
    fn a_folder_inside_the_repository_opens_the_repository() {
        let root = repo("start-inside");
        let inside = root.join("deep/er");
        std::fs::create_dir_all(&inside).unwrap();
        let opening = Opening {
            yes: false,
            save_local_settings: false,
            interactive: false,
        };
        let app = open_app(inside, &opening, false, false);
        assert_eq!(app.repo_path, crate::git::real_path(&root).unwrap());
        assert_eq!(app.repo_name, root.file_name().unwrap().to_string_lossy());
        let head = app.head_hash.clone().expect("a commit");
        let labels = app.ref_labels.get(&head).expect("labels on HEAD");
        assert!(labels.iter().any(|label| label.is_head), "{labels:?}");
    }

    /// A switch closes the repository as a quit does and opens the other
    /// as a start does: forth and back, each is found in the view it was
    /// left in, and nothing is asked for when no switch is pending.
    #[test]
    fn a_switch_forth_and_back_finds_both_sessions() {
        // The real paths, as ghh keeps them: the temp folder is behind a
        // link on macOS.
        let (one, two) = (crate::git::real_path(&repo("switch-one")).unwrap(), crate::git::real_path(&repo("switch-two")).unwrap());
        let opening = Opening {
            yes: false,
            save_local_settings: false,
            interactive: true,
        };
        let press = |app: &mut crate::app::App, key: char| {
            app.process_key(KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE));
        };
        let mut app = open_app(one.clone(), &opening, true, false);
        assert!(app.session_guard.is_some() && app.interactive);
        assert!(!switch_repository(&mut app, &opening));

        // A shell in the first one (`!`, G-0056): kept over the switch.
        #[cfg(unix)]
        {
            let screen = ratatui::layout::Rect::new(0, 0, 100, 40);
            crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(screen)));
            press(&mut app, '!');
            assert!(app.shell_shown());
            app.process_key(KeyEvent::new(KeyCode::Char('\\'), KeyModifiers::CONTROL));
        }
        press(&mut app, '5');
        app.switch_request = Some(two.clone());
        assert!(switch_repository(&mut app, &opening));
        assert_eq!(app.repo_path, two);
        #[cfg(unix)]
        assert!(app.shell.shell.is_none() && app.shell.count_for(&one, false) == 1, "kept, not the second one's");
        assert!(app.switch_request.is_none() && app.session_guard.is_some());
        assert_eq!(Session::load(&one).map(|session| session.view), Some(6));
        assert_eq!(app.current_view(), Some(1), "no session of the second one yet");
        assert_eq!(app.repo_name, two.file_name().unwrap().to_string_lossy());
        // The popup says from where to where; no key but Enter and Esc
        // closes it and none reaches the view behind.
        let notice = app.switched_notice.as_ref().expect("the popup");
        assert_eq!(notice.from_name, one.file_name().unwrap().to_string_lossy());
        assert_eq!((notice.from_path.as_str(), notice.to_path.as_str()), (one.to_str().unwrap(), two.to_str().unwrap()));
        assert!(notice.branch.is_some());
        press(&mut app, '2');
        assert!(app.switched_notice.is_some());
        assert_eq!(app.current_view(), Some(1));
        app.process_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.switched_notice.is_none());

        press(&mut app, '2');
        app.switch_request = Some(one.clone());
        assert!(switch_repository(&mut app, &opening));
        assert_eq!(app.repo_path, one);
        #[cfg(unix)]
        assert!(app.shell.shell.is_some() && !app.shell_shown(), "its shell again, hidden");
        assert_eq!(Session::load(&two).map(|session| session.view), Some(2));
        assert_eq!(app.current_view(), Some(6), "back in the stashes view");
        app.process_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.switched_notice.is_none());
        assert_eq!(app.current_view(), Some(6), "Esc closed the popup, not the view");

        // Closed in the Repositories view: the next start is there
        // again, as with every other view.
        press(&mut app, 'i');
        assert_eq!(app.current_view(), Some(9));
        super::close_app(&mut app);
        assert_eq!(Session::load(&one).map(|session| session.view), Some(9));
        let app = open_app(one.clone(), &opening, true, false);
        assert_eq!(app.current_view(), Some(9));
        for dir in [one, two] {
            let _ = std::fs::remove_dir_all(dir.parent().unwrap());
        }
    }

    // ── A folder that is no repository ────────────────────

    /// ghh as a person starts it in a folder that is no repository.
    fn opened_outside(name: &str) -> (crate::app::App, std::path::PathBuf, Opening) {
        let dir = std::env::temp_dir().join(format!("ghh-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let opening = Opening {
            yes: false,
            save_local_settings: false,
            interactive: true,
        };
        let mut app = open_app(dir.clone(), &opening, true, false);
        // The failed reading of the history ends in the background.
        while app.history_loading {
            app.maybe_finish_history_load();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        (app, dir, opening)
    }

    const REPOS: Option<usize> = Some(9);
    const OPTIONS: Option<usize> = Some(8);

    fn press(app: &mut crate::app::App, code: KeyCode) {
        assert!(!app.process_key(KeyEvent::new(code, KeyModifiers::NONE)), "{code:?} quits");
    }

    /// Repos is what there is to do: it is on screen and says why. The
    /// arrows go between it and Options, both ways.
    #[test]
    fn without_a_repository_the_arrows_go_between_repos_and_options() {
        let (mut app, dir, _) = opened_outside("outside-arrows");
        assert_eq!(app.current_view(), REPOS);
        let said = app.status_message.clone().unwrap_or_default();
        assert!(said.starts_with("Not a git repository: "), "{said}");
        for arrow in [KeyCode::Right, KeyCode::Left] {
            for view in [OPTIONS, REPOS, OPTIONS, REPOS] {
                press(&mut app, arrow);
                assert_eq!(app.current_view(), view, "{arrow:?}");
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The keys of the other views and of what needs a repository leave
    /// the view as it is and say why. Esc ends in Repos: there is no
    /// commit list under it.
    #[test]
    fn without_a_repository_the_other_views_do_not_open() {
        let (mut app, dir, _) = opened_outside("outside-keys");
        for (from, open) in [(REPOS, 'i'), (OPTIONS, 'o')] {
            press(&mut app, KeyCode::Char(open));
            for key in "123456btsSuUfF-".chars() {
                app.status_message = None;
                // In Options `-` is the previous value.
                if key == '-' && from == OPTIONS {
                    continue;
                }
                press(&mut app, KeyCode::Char(key));
                assert_eq!(app.current_view(), from, "{key}");
                let said = app.status_message.clone().unwrap_or_default();
                assert!(said.starts_with("Not a git repository"), "{key}: {said}");
            }
        }
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.current_view(), REPOS);
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.current_view(), REPOS);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The strip names every view; those that cannot be opened are gray
    /// and a click on one opens nothing.
    #[test]
    fn without_a_repository_the_other_views_are_gray() {
        use crate::ui::helpers::{MUTED, view_title};
        let (mut app, dir, _) = opened_outside("outside-gray");
        let colour = |app: &crate::app::App, label: &str| {
            let line = view_title(&app.title_layout(200), app.base_view());
            let span = line.spans.iter().find(|span| span.content == label);
            span.unwrap_or_else(|| panic!("no {label}")).style.fg
        };
        let others = ["1 List", "2 Branches", "3 Tags", "4 Staging", "5 Stashes", "6 Reflog", "u Undo"];
        for label in others {
            assert_eq!(colour(&app, label), Some(MUTED), "{label}");
        }
        assert_ne!(colour(&app, "o Options"), Some(MUTED));
        assert_ne!(colour(&app, "i Repos"), Some(MUTED));
        let layout = app.title_layout(200);
        for (view, (label, start, _)) in layout.views.iter().zip(&layout.strip) {
            app.click_title(*start, 200);
            let expected = if *view == 8 { OPTIONS } else { REPOS };
            assert_eq!(app.current_view(), expected, "{label}");
            press(&mut app, KeyCode::Char('i'));
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A repository opened from there has every view again, in colour.
    #[test]
    fn a_repository_opened_from_outside_has_every_view() {
        let (mut app, dir, opening) = opened_outside("outside-switch");
        let root = repo("outside-switch-to");
        app.request_switch(&root);
        assert!(switch_repository(&mut app, &opening));
        app.switched_notice = None;
        assert_eq!(app.current_view(), Some(1));
        press(&mut app, KeyCode::Char('3'));
        assert_eq!(app.current_view(), Some(4));
        let line = crate::ui::helpers::view_title(&app.title_layout(200), app.base_view());
        let list = line.spans.iter().find(|span| span.content == "1 List").unwrap();
        assert_ne!(list.style.fg, Some(crate::ui::helpers::MUTED));
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
    }
}

#[cfg(test)]
mod cli_tests {
    use super::Cli;
    use clap::Parser;

    /// The repository is the positional argument, `--path`, or the
    /// current directory.
    #[test]
    fn repo_path_positional_flag_or_default() {
        let cli = Cli::try_parse_from(["ghh"]).unwrap();
        assert_eq!(
            cli.repo_positional.clone().unwrap_or(cli.path.clone()),
            std::path::PathBuf::from(".")
        );
        let cli = Cli::try_parse_from(["ghh", "/tmp/repo"]).unwrap();
        assert_eq!(
            cli.repo_positional.clone().unwrap_or(cli.path.clone()),
            std::path::PathBuf::from("/tmp/repo")
        );
        let cli = Cli::try_parse_from(["ghh", "--path", "/tmp/repo"]).unwrap();
        assert_eq!(
            cli.repo_positional.clone().unwrap_or(cli.path.clone()),
            std::path::PathBuf::from("/tmp/repo")
        );
        // Both at once is a user error, not a silent precedence.
        assert!(Cli::try_parse_from(["ghh", "/a", "--path", "/b"]).is_err());
    }

    /// `--version` names the program, its version and build, and the
    /// settings file it reads.
    #[test]
    fn version_says_where_the_settings_are() {
        let text = crate::version_text();
        for part in [
            "GIT Handy Helper",
            concat!("Version: ", env!("CARGO_PKG_VERSION")),
            "Build hash: ",
            "Build date: ",
        ] {
            assert!(text.contains(part), "{part:?} missing in\n{text}");
        }
        let last = text.lines().last().unwrap();
        assert!(last.starts_with("Config: ") && last.ends_with("ghh-settings.json"), "{last}");
        assert!(last.contains(&crate::settings::global_settings_path().display().to_string()));
    }

    /// `faq` is a subcommand; a directory of that name is still reachable
    /// as `./faq` or `--path faq`.
    #[test]
    fn faq_is_a_subcommand_beside_the_repo_argument() {
        use super::Command;
        let cli = Cli::try_parse_from(["ghh", "faq"]).unwrap();
        assert!(matches!(cli.command, Some(Command::Faq { .. })));
        assert!(cli.repo_positional.is_none());

        let cli = Cli::try_parse_from(["ghh", "faq", "stash", "pop", "-k", "E", "--json"]).unwrap();
        let Some(Command::Faq { words, key, json }) = cli.command else {
            panic!("not parsed as faq");
        };
        assert_eq!(
            (words, key, json),
            (
                vec!["stash".to_string(), "pop".to_string()],
                vec!["E".to_string()],
                true
            )
        );

        for args in [vec!["ghh", "./faq"], vec!["ghh", "--path", "faq"]] {
            let cli = Cli::try_parse_from(args).unwrap();
            assert!(cli.command.is_none());
            assert!(cli.repo_positional.unwrap_or(cli.path).ends_with("faq"));
        }
        assert!(
            Cli::try_parse_from(["ghh", "/tmp/repo"])
                .unwrap()
                .command
                .is_none()
        );
    }
}

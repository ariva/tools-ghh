//! What goes over the event bus: the events themselves, the screen and
//! action names in them, their time stamp and the trace levels.

use chrono::Local;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::time::{Duration, Instant};

/// Timestamp carrying both a monotonic `Instant` (for elapsed-ms math) and a
/// formatted local wall-clock string (for human-readable display).
#[derive(Debug, Clone)]
pub struct EventTime {
    /// For time differences only (`EventBus::elapsed_ms`); never shown.
    #[allow(dead_code)]
    pub instant: Instant,
    /// Local wall-clock time formatted as `"YYYY-MM-DD HH:MM:SS.mmm"`:
    /// several events fall into one second.
    pub local: String,
}

impl EventTime {
    /// The time of day alone, `"HH:MM:SS.mmm"`.
    pub fn clock(&self) -> &str {
        &self.local["YYYY-MM-DD ".len()..]
    }

    /// The current moment, on both clocks.
    pub fn now() -> Self {
        Self {
            instant: Instant::now(),
            local: Local::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string(),
        }
    }
}

/// Human-readable identifier for each logical screen/mode.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(dead_code)]
pub enum ScreenId {
    CommitList,
    CommitEdit,
    CommitEditMessage,
    Staging,
    Stash,
    Refs,
    RemoteBranches,
    Tags,
    Undo,
    Options,
    Repos,
    Reflog,
    Compare,
    Conflict,
    StagingMessageEditor,
    SquashPicker,
    SquashMessageEditor,
    Confirm,
    Debugger,
}

impl ScreenId {
    /// The key of the per-screen render times in the `--stats` report; the
    /// three lists of refs are one screen there.
    pub fn as_str(&self) -> &'static str {
        match self {
            ScreenId::CommitList => "commit-list",
            ScreenId::CommitEdit => "commit-edit",
            ScreenId::CommitEditMessage => "commit-edit-message",
            ScreenId::Staging => "staging",
            ScreenId::Stash => "stash",
            ScreenId::Refs | ScreenId::RemoteBranches | ScreenId::Tags => "refs",
            ScreenId::Undo => "undo",
            ScreenId::Options => "options",
            ScreenId::Repos => "repos",
            ScreenId::Reflog => "reflog",
            ScreenId::Compare => "compare",
            ScreenId::Conflict => "conflict",
            ScreenId::StagingMessageEditor => "staging-msg-editor",
            ScreenId::SquashPicker => "squash-picker",
            ScreenId::SquashMessageEditor => "squash-msg-editor",
            ScreenId::Confirm => "confirm",
            ScreenId::Debugger => "debugger",
        }
    }

    /// The name as the app writes it, for the debug log and the log file.
    pub fn title(&self) -> &'static str {
        match self {
            ScreenId::CommitList => "Commit list",
            ScreenId::CommitEdit => "Edit commit",
            ScreenId::CommitEditMessage | ScreenId::StagingMessageEditor | ScreenId::SquashMessageEditor => {
                "Message editor"
            }
            ScreenId::Staging => "Staging",
            ScreenId::Stash => "Stashes",
            ScreenId::Refs => "Branches",
            ScreenId::RemoteBranches => "Remote branches",
            ScreenId::Tags => "Tags",
            ScreenId::Undo => "Undo",
            ScreenId::Options => "Options",
            ScreenId::Repos => "Repositories",
            ScreenId::Reflog => "Reflog",
            ScreenId::Compare => "Compare",
            ScreenId::Conflict => "Conflict",
            ScreenId::SquashPicker => "Squash",
            ScreenId::Confirm => "Question",
            ScreenId::Debugger => "Debug log",
        }
    }
}

impl std::fmt::Display for ScreenId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.title())
    }
}

/// Convert a crossterm `KeyEvent` to a short human-readable string (e.g. `"Ctrl+S"`, `"j"`).
///
/// Modifiers come first, always in the order Ctrl, Alt, Shift. A key
/// without a name here is `"?"`.
pub fn format_key_event(key: KeyEvent) -> String {
    let mut mods = Vec::new();
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        mods.push("Ctrl");
    }
    if key.modifiers.contains(KeyModifiers::ALT) {
        mods.push("Alt");
    }
    // Shift and a character is another character: `G`, not `Shift+G`.
    if key.modifiers.contains(KeyModifiers::SHIFT) && !(mods.is_empty() && matches!(key.code, KeyCode::Char(_))) {
        mods.push("Shift");
    }
    let name = match key.code {
        KeyCode::Char(' ') => "Space".into(),
        KeyCode::Char(c) => format!("{c}"),
        KeyCode::Enter => "Enter".into(),
        KeyCode::Esc => "Esc".into(),
        KeyCode::Backspace => "Backspace".into(),
        KeyCode::Delete => "Delete".into(),
        KeyCode::Tab => "Tab".into(),
        KeyCode::BackTab => "BackTab".into(),
        KeyCode::Up => "↑".into(),
        KeyCode::Down => "↓".into(),
        KeyCode::Left => "←".into(),
        KeyCode::Right => "→".into(),
        KeyCode::Home => "Home".into(),
        KeyCode::End => "End".into(),
        KeyCode::PageUp => "PageUp".into(),
        KeyCode::PageDown => "PageDown".into(),
        KeyCode::F(n) => format!("F{n}"),
        _ => "?".into(),
    };
    if mods.is_empty() {
        name
    } else {
        format!("{}+{name}", mods.join("+"))
    }
}

/// High-level application actions (emitted after execution).
#[derive(Debug, Clone)]
pub enum ActionKind {
    /// A commit was rewritten by the edit view.
    CommitModified,
    /// `count` commits were squashed into one.
    CommitSquashed { count: usize },
    /// A commit was made in the staging view, or the staged changes were
    /// put into the last commit.
    CommitCreated,
    /// The side branch of the merge commit `hash` was folded in the list.
    BranchCollapsed { hash: String },
    /// The side branch of the merge commit `hash` was unfolded in the list.
    BranchExpanded { hash: String },
    /// An entry of a menu was run, by its text.
    Menu(&'static str),
}

impl ActionKind {
    /// What was done, in plain words; a hash is cut to 7 characters.
    pub fn text(&self) -> String {
        let short = |hash: &str| hash[..hash.len().min(7)].to_string();
        match self {
            ActionKind::CommitModified => "commit rewritten".into(),
            ActionKind::CommitSquashed { count } => format!("{count} commits squashed"),
            ActionKind::CommitCreated => "commit made".into(),
            ActionKind::BranchCollapsed { hash } => format!("merge {} folded", short(hash)),
            ActionKind::BranchExpanded { hash } => format!("merge {} unfolded", short(hash)),
            ActionKind::Menu(label) => format!("menu: {label}"),
        }
    }
}

/// Variant order is severity order (Trace < Debug < Info < Warn < Error),
/// so the derived `Ord` gives min-level filtering for free.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[allow(dead_code)]
pub enum TraceLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

impl TraceLevel {
    /// The word of the rows of this level in the debug log.
    pub fn as_str(self) -> &'static str {
        match self {
            TraceLevel::Trace => "trace",
            TraceLevel::Debug => "debug",
            TraceLevel::Info => "info",
            TraceLevel::Warn => "warning",
            TraceLevel::Error => "error",
        }
    }

    /// Parse the settings `debug` value ("TRACE"/"DEBUG"/"INFO"/"WARN"/
    /// "ERROR", case-insensitive). None for anything else.
    pub fn from_setting(value: &str) -> Option<Self> {
        match value.to_ascii_uppercase().as_str() {
            "TRACE" => Some(TraceLevel::Trace),
            "DEBUG" => Some(TraceLevel::Debug),
            "INFO" => Some(TraceLevel::Info),
            "WARN" => Some(TraceLevel::Warn),
            "ERROR" => Some(TraceLevel::Error),
            _ => None,
        }
    }

    /// The canonical settings-file spelling of this level.
    pub fn setting_str(self) -> &'static str {
        match self {
            TraceLevel::Trace => "TRACE",
            TraceLevel::Debug => "DEBUG",
            TraceLevel::Info => "INFO",
            TraceLevel::Warn => "WARN",
            TraceLevel::Error => "ERROR",
        }
    }
}

/// All events emitted by the application.
///
/// They go to a log file too: none may carry a password or typed text.
#[derive(Debug, Clone)]
pub enum AppEvent {
    /// A key or a click, and the screen that got it.
    KeyPress {
        display: String, // "Ctrl+S", "j", "Enter", "column 12, row 5", …
        /// A mouse button, no key.
        click: bool,
        screen: ScreenId,
        /// What it does, when that is known.
        does: Option<String>,
        /// How long handling it took; `None` while it is handled.
        took: Option<Duration>,
        at: EventTime,
    },
    /// Keys typed into a text field in a row: how many, never which.
    Typed {
        count: usize,
        screen: ScreenId,
        at: EventTime,
    },
    /// The app went from one screen to another.
    ScreenChange {
        from: ScreenId,
        to: ScreenId,
        /// From the key to the first frame of the new screen.
        drawn: Option<Duration>,
        at: EventTime,
    },
    /// A message of the status line.
    Status {
        text: String,
        error: bool,
        at: EventTime,
    },
    /// Something was read or computed, and how long that took.
    Timing {
        what: String,
        took: Duration,
        at: EventTime,
    },
    /// Something was done to the repository or the list (see `ActionKind`).
    Action {
        kind: ActionKind,
        screen: ScreenId,
        at: EventTime,
    },
    /// A log line: a `tracing` call forwarded from anywhere in the app, or
    /// a message traced on the bus directly.
    #[allow(dead_code)]
    Trace {
        level: TraceLevel,
        msg: String,
        at: EventTime,
    },
}

impl AppEvent {
    /// When the event was emitted.
    pub fn at(&self) -> &EventTime {
        match self {
            AppEvent::KeyPress { at, .. }
            | AppEvent::Typed { at, .. }
            | AppEvent::ScreenChange { at, .. }
            | AppEvent::Status { at, .. }
            | AppEvent::Timing { at, .. }
            | AppEvent::Action { at, .. }
            | AppEvent::Trace { at, .. } => at,
        }
    }

    /// The kind as the debug log names it: one word of at most seven letters.
    pub fn kind(&self) -> &'static str {
        match self {
            AppEvent::KeyPress { click: true, .. } => "click",
            AppEvent::KeyPress { .. } => "key",
            AppEvent::Typed { .. } => "typed",
            AppEvent::ScreenChange { .. } => "screen",
            AppEvent::Status { error: true, .. } => "error",
            AppEvent::Status { .. } => "status",
            AppEvent::Timing { .. } => "load",
            AppEvent::Action { .. } => "action",
            AppEvent::Trace { level, .. } => level.as_str(),
        }
    }

    /// How long it took, for what takes time.
    pub fn took(&self) -> Option<Duration> {
        match self {
            AppEvent::KeyPress { took, .. } => *took,
            AppEvent::ScreenChange { drawn, .. } => *drawn,
            AppEvent::Timing { took, .. } => Some(*took),
            _ => None,
        }
    }

    /// What happened, on one line. `with_screen`: keys, clicks and actions
    /// name the screen first, in a column; a narrow terminal has no room
    /// for it.
    pub fn text(&self, with_screen: bool) -> String {
        let on = |screen: &ScreenId| match with_screen {
            true => format!("{:<16}", screen.title()),
            false => String::new(),
        };
        let line = match self {
            AppEvent::KeyPress { display, click, screen, does, .. } => {
                let width = if *click { 18 } else { 10 };
                format!("{}{display:<width$} {}", on(screen), does.as_deref().unwrap_or_default())
            }
            AppEvent::Typed { count: 1, screen, .. } => format!("{}1 key typed", on(screen)),
            AppEvent::Typed { count, screen, .. } => format!("{}{count} keys typed", on(screen)),
            AppEvent::ScreenChange { from, to, .. } => format!("{from} \u{2192} {to}"),
            AppEvent::Status { text, .. } => text.clone(),
            AppEvent::Timing { what, .. } => what.clone(),
            AppEvent::Action { kind, screen, .. } => format!("{}{}", on(screen), kind.text()),
            AppEvent::Trace { msg, .. } => msg.clone(),
        };
        // A message of git can have lines: here it is one.
        line.trim_end().replace(['\n', '\r', '\t'], " ")
    }
}

/// A time as the debug log shows it: `0.4 ms`, `412 ms`, `2.31 s`.
pub fn took_text(took: Duration) -> String {
    let ms = took.as_secs_f64() * 1000.0;
    match ms {
        _ if ms < 99.95 => format!("{ms:.1} ms"),
        _ if ms < 999.5 => format!("{ms:.0} ms"),
        _ => format!("{:.2} s", ms / 1000.0),
    }
}

/// `text` with the name and password of every address in it taken out:
/// `https://me:secret@host/x` is `https://***@host/x`. `git@` stays, it is
/// the same for everybody.
pub fn without_passwords(text: &str) -> String {
    let mut clean = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (before, after) = rest.split_at(at + 3);
        clean.push_str(before);
        let end = after.find(|c: char| c == '/' || c.is_whitespace()).unwrap_or(after.len());
        rest = match after[..end].rfind('@') {
            Some(user) if &after[..user] != "git" => {
                clean.push_str("***");
                &after[user..]
            }
            _ => after,
        };
    }
    clean.push_str(rest);
    clean
}

#[cfg(test)]
mod trace_level_tests {
    use super::TraceLevel;

    #[test]
    fn parses_settings_values_case_insensitive() {
        assert_eq!(TraceLevel::from_setting("INFO"), Some(TraceLevel::Info));
        assert_eq!(TraceLevel::from_setting("warn"), Some(TraceLevel::Warn));
        assert_eq!(TraceLevel::from_setting("Debug"), Some(TraceLevel::Debug));
        assert_eq!(TraceLevel::from_setting("error"), Some(TraceLevel::Error));
        assert_eq!(TraceLevel::from_setting("trace"), Some(TraceLevel::Trace));
        assert_eq!(TraceLevel::from_setting("verbose"), None);
    }

    #[test]
    fn severity_order_drives_min_level_filtering() {
        // "debug: INFO" must show Info/Warn/Error and hide Debug.
        let min = TraceLevel::Info;
        assert!(TraceLevel::Info >= min);
        assert!(TraceLevel::Error >= min);
        assert!(TraceLevel::Debug < min);
        assert!(TraceLevel::Trace < TraceLevel::Debug);
        // Round-trip: what save_settings writes, from_setting reads back.
        for level in [
            TraceLevel::Trace,
            TraceLevel::Debug,
            TraceLevel::Info,
            TraceLevel::Warn,
            TraceLevel::Error,
        ] {
            assert_eq!(TraceLevel::from_setting(level.setting_str()), Some(level));
        }
    }
}

#[cfg(test)]
mod event_tests {
    use super::*;

    /// The name `format_key_event` gives a key with these modifiers.
    fn key(code: KeyCode, modifiers: KeyModifiers) -> String {
        format_key_event(KeyEvent::new(code, modifiers))
    }

    #[test]
    fn keys_are_named_as_the_user_knows_them() {
        let none = KeyModifiers::NONE;
        assert_eq!(key(KeyCode::Char('j'), none), "j");
        assert_eq!(key(KeyCode::Char('D'), none), "D");
        assert_eq!(key(KeyCode::Char(' '), none), "Space");
        assert_eq!(key(KeyCode::Enter, none), "Enter");
        assert_eq!(key(KeyCode::Esc, none), "Esc");
        assert_eq!(key(KeyCode::Backspace, none), "Backspace");
        assert_eq!(key(KeyCode::Delete, none), "Delete");
        assert_eq!(key(KeyCode::Tab, none), "Tab");
        assert_eq!(key(KeyCode::BackTab, none), "BackTab");
        assert_eq!(key(KeyCode::Up, none), "↑");
        assert_eq!(key(KeyCode::Down, none), "↓");
        assert_eq!(key(KeyCode::Left, none), "←");
        assert_eq!(key(KeyCode::Right, none), "→");
        assert_eq!(key(KeyCode::Home, none), "Home");
        assert_eq!(key(KeyCode::End, none), "End");
        assert_eq!(key(KeyCode::PageUp, none), "PageUp");
        assert_eq!(key(KeyCode::PageDown, none), "PageDown");
        assert_eq!(key(KeyCode::F(5), none), "F5");
        assert_eq!(key(KeyCode::Insert, none), "?", "a key without a name");
    }

    #[test]
    fn modifiers_come_first_in_a_fixed_order() {
        assert_eq!(key(KeyCode::Char('s'), KeyModifiers::CONTROL), "Ctrl+s");
        assert_eq!(key(KeyCode::Enter, KeyModifiers::SHIFT), "Shift+Enter");
        assert_eq!(key(KeyCode::Char('G'), KeyModifiers::SHIFT), "G");
        assert_eq!(
            key(
                KeyCode::Char('d'),
                KeyModifiers::ALT | KeyModifiers::CONTROL
            ),
            "Ctrl+Alt+d"
        );
        assert_eq!(
            key(
                KeyCode::Enter,
                KeyModifiers::SHIFT | KeyModifiers::CONTROL | KeyModifiers::ALT
            ),
            "Ctrl+Alt+Shift+Enter"
        );
    }

    /// What the debug log shows of each event: its kind, its text and how
    /// long it took.
    #[test]
    fn each_event_has_a_kind_a_text_and_maybe_a_time() {
        let at = EventTime::now;
        let ms = Duration::from_millis;
        let mut key = AppEvent::KeyPress {
            display: "j".into(),
            click: false,
            screen: ScreenId::CommitList,
            does: Some("move down".into()),
            took: Some(ms(2)),
            at: at(),
        };
        let seen = |event: &AppEvent| (event.kind(), event.text(false), event.took());
        assert_eq!(seen(&key), ("key", "j          move down".into(), Some(ms(2))));
        assert_eq!(key.text(true), "Commit list     j          move down");
        if let AppEvent::KeyPress { click, does, .. } = &mut key {
            (*click, *does) = (true, None);
        }
        assert_eq!(seen(&key).0, "click");
        assert_eq!(key.text(false), "j", "nothing known of what it does");

        let screen = ScreenId::Staging;
        let typed = AppEvent::Typed { count: 12, screen: screen.clone(), at: at() };
        assert_eq!(seen(&typed), ("typed", "12 keys typed".into(), None));
        let change =
            AppEvent::ScreenChange { from: ScreenId::Refs, to: ScreenId::Tags, drawn: Some(ms(5)), at: at() };
        assert_eq!(seen(&change), ("screen", "Branches \u{2192} Tags".into(), Some(ms(5))));
        let status = |error| AppEvent::Status { text: "one\ntwo".into(), error, at: at() };
        assert_eq!(seen(&status(false)), ("status", "one two".into(), None), "one line");
        assert_eq!(status(true).kind(), "error");
        let load = AppEvent::Timing { what: "commits of main".into(), took: ms(38), at: at() };
        assert_eq!(seen(&load), ("load", "commits of main".into(), Some(ms(38))));
        let action = AppEvent::Action { kind: ActionKind::CommitSquashed { count: 3 }, screen, at: at() };
        assert_eq!(seen(&action), ("action", "3 commits squashed".into(), None));
        let trace = AppEvent::Trace { level: TraceLevel::Warn, msg: "slow".into(), at: at() };
        assert_eq!(seen(&trace), ("warning", "slow".into(), None));
        assert_eq!(trace.at().clock().len(), "HH:MM:SS.mmm".len());
    }

    #[test]
    fn actions_name_what_was_done() {
        let folded = |hash: &str| ActionKind::BranchCollapsed { hash: hash.into() }.text();
        assert_eq!(folded("0123456789abcdef"), "merge 0123456 folded");
        assert_eq!(folded("abc"), "merge abc folded", "a short hash is not cut");
        assert_eq!(ActionKind::Menu("Copy hash").text(), "menu: Copy hash");
    }

    #[test]
    fn times_are_short() {
        let text = |us| took_text(Duration::from_micros(us));
        assert_eq!(
            [text(40), text(1_250), text(99_970), text(412_300), text(999_600), text(12_345_000)],
            ["0.0 ms", "1.2 ms", "100 ms", "412 ms", "1.00 s", "12.35 s"]
        );
    }

    /// The log file keeps what the debug log shows: no password of an
    /// address may reach either.
    #[test]
    fn passwords_of_addresses_are_taken_out() {
        for (said, kept) in [
            ("fetch https://me:secret@host/a.git: no", "fetch https://***@host/a.git: no"),
            ("'https://token@host' failed", "'https://***@host' failed"),
            ("https://me:p@ss@host/x", "https://***@host/x"),
            ("a https://x:1@h/ b http://y:2@i/", "a https://***@h/ b http://***@i/"),
            ("ssh://git@host/a.git", "ssh://git@host/a.git"),
            ("https://host/a@b", "https://host/a@b"),
            ("git@host:a.git, me@mail", "git@host:a.git, me@mail"),
            ("", ""),
        ] {
            assert_eq!(without_passwords(said), kept);
        }
    }
}

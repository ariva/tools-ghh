//! What goes over the event bus: the events themselves, the screen and
//! action names in them, their time stamp and the trace levels.

use chrono::Local;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::time::Instant;

/// Timestamp carrying both a monotonic `Instant` (for elapsed-ms math) and a
/// formatted local wall-clock string (for human-readable display).
#[derive(Debug, Clone)]
pub struct EventTime {
    /// For time differences only (`EventBus::elapsed_ms`); never shown.
    #[allow(dead_code)]
    pub instant: Instant,
    /// Local wall-clock time formatted as `"YYYY-MM-DD HH:MM:SS"`.
    pub local: String,
}

impl EventTime {
    /// The current moment, on both clocks.
    pub fn now() -> Self {
        Self {
            instant: Instant::now(),
            local: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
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
    Undo,
    Options,
    Repos,
    Reflog,
    Compare,
    StagingMessageEditor,
    SquashPicker,
    SquashMessageEditor,
    Confirm,
    Debugger,
}

impl ScreenId {
    /// The name in the log and the debugger, and the key of the per-screen
    /// render times in the `--stats` report.
    pub fn as_str(&self) -> &'static str {
        match self {
            ScreenId::CommitList => "commit-list",
            ScreenId::CommitEdit => "commit-edit",
            ScreenId::CommitEditMessage => "commit-edit-message",
            ScreenId::Staging => "staging",
            ScreenId::Stash => "stash",
            ScreenId::Refs => "refs",
            ScreenId::Undo => "undo",
            ScreenId::Options => "options",
            ScreenId::Repos => "repos",
            ScreenId::Reflog => "reflog",
            ScreenId::Compare => "compare",
            ScreenId::StagingMessageEditor => "staging-msg-editor",
            ScreenId::SquashPicker => "squash-picker",
            ScreenId::SquashMessageEditor => "squash-msg-editor",
            ScreenId::Confirm => "confirm",
            ScreenId::Debugger => "debugger",
        }
    }
}

impl std::fmt::Display for ScreenId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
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
    if key.modifiers.contains(KeyModifiers::SHIFT) {
        mods.push("Shift");
    }
    let name = match key.code {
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
}

impl ActionKind {
    /// The name in the log and the debugger; a hash is cut to 7 characters.
    pub fn as_str(&self) -> String {
        match self {
            ActionKind::CommitModified => "commit-modified".into(),
            ActionKind::CommitSquashed { count } => format!("commit-squashed({})", count),
            ActionKind::CommitCreated => "commit-created".into(),
            ActionKind::BranchCollapsed { hash } => {
                format!("branch-collapsed({})", &hash[..hash.len().min(7)])
            }
            ActionKind::BranchExpanded { hash } => {
                format!("branch-expanded({})", &hash[..hash.len().min(7)])
            }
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
    /// Three-letter tag for the debugger rows.
    pub fn as_str(self) -> &'static str {
        match self {
            TraceLevel::Trace => "TRC",
            TraceLevel::Debug => "DBG",
            TraceLevel::Info => "INF",
            TraceLevel::Warn => "WRN",
            TraceLevel::Error => "ERR",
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
#[derive(Debug, Clone)]
pub enum AppEvent {
    /// A key the user (or `--auto`) pressed, and the screen that got it.
    KeyPress {
        display: String, // "Ctrl+S", "j", "Enter", …
        screen: ScreenId,
        at: EventTime,
    },
    /// A key press moved the app from one screen to another.
    ScreenChange {
        from: ScreenId,
        to: ScreenId,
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
            AppEvent::KeyPress { at, .. } => at,
            AppEvent::ScreenChange { at, .. } => at,
            AppEvent::Action { at, .. } => at,
            AppEvent::Trace { at, .. } => at,
        }
    }

    /// Short uppercase tag for display, always four characters wide.
    pub fn type_tag(&self) -> &'static str {
        match self {
            AppEvent::KeyPress { .. } => "KEY ",
            AppEvent::ScreenChange { .. } => "SCRN",
            AppEvent::Action { .. } => "ACT ",
            AppEvent::Trace { .. } => "TRC ",
        }
    }

    /// Human-readable description (without timestamp / tag).
    pub fn description(&self) -> String {
        match self {
            AppEvent::KeyPress {
                display, screen, ..
            } => format!("{:<22} {}", screen.as_str(), display),
            AppEvent::ScreenChange { from, to, .. } => {
                format!("{} \u{2192} {}", from.as_str(), to.as_str())
            }
            AppEvent::Action { kind, screen, .. } => {
                format!("{:<22} {}", screen.as_str(), kind.as_str())
            }
            AppEvent::Trace { level, msg, .. } => format!("[{}] {}", level.as_str(), msg),
        }
    }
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

    /// What the debugger prints for each kind of event: a four-letter tag
    /// and a description.
    #[test]
    fn each_event_has_a_tag_and_a_description() {
        let at = EventTime::now;
        let key = AppEvent::KeyPress {
            display: "j".into(),
            screen: ScreenId::CommitList,
            at: at(),
        };
        assert_eq!(key.type_tag(), "KEY ");
        assert_eq!(key.description(), format!("{:<22} j", "commit-list"));

        let change = AppEvent::ScreenChange {
            from: ScreenId::CommitList,
            to: ScreenId::Debugger,
            at: at(),
        };
        assert_eq!(change.type_tag(), "SCRN");
        assert_eq!(change.description(), "commit-list → debugger");

        let action = AppEvent::Action {
            kind: ActionKind::CommitSquashed { count: 3 },
            screen: ScreenId::SquashPicker,
            at: at(),
        };
        assert_eq!(action.type_tag(), "ACT ");
        assert_eq!(
            action.description(),
            format!("{:<22} commit-squashed(3)", "squash-picker")
        );

        let trace = AppEvent::Trace {
            level: TraceLevel::Warn,
            msg: "slow".into(),
            at: at(),
        };
        assert_eq!(trace.type_tag(), "TRC ");
        assert_eq!(trace.description(), "[WRN] slow");
        for event in [&key, &change, &action, &trace] {
            assert_eq!(event.at().local.len(), "YYYY-MM-DD HH:MM:SS".len());
        }
    }

    #[test]
    fn actions_name_what_was_done() {
        assert_eq!(ActionKind::CommitModified.as_str(), "commit-modified");
        assert_eq!(ActionKind::CommitCreated.as_str(), "commit-created");
        assert_eq!(
            ActionKind::BranchCollapsed {
                hash: "0123456789abcdef".into()
            }
            .as_str(),
            "branch-collapsed(0123456)"
        );
        assert_eq!(
            ActionKind::BranchExpanded { hash: "abc".into() }.as_str(),
            "branch-expanded(abc)",
            "a short hash is not cut"
        );
    }

    #[test]
    fn trace_levels_have_a_three_letter_tag() {
        let tags: Vec<&str> = [
            TraceLevel::Trace,
            TraceLevel::Debug,
            TraceLevel::Info,
            TraceLevel::Warn,
            TraceLevel::Error,
        ]
        .into_iter()
        .map(TraceLevel::as_str)
        .collect();
        assert_eq!(tags, vec!["TRC", "DBG", "INF", "WRN", "ERR"]);
    }

    /// Every screen has its own name, and Display prints that name.
    #[test]
    fn screen_names_are_unique() {
        let screens = [
            ScreenId::CommitList,
            ScreenId::CommitEdit,
            ScreenId::CommitEditMessage,
            ScreenId::Staging,
            ScreenId::Stash,
            ScreenId::Refs,
            ScreenId::Undo,
            ScreenId::Options,
            ScreenId::Repos,
            ScreenId::Reflog,
            ScreenId::Compare,
            ScreenId::StagingMessageEditor,
            ScreenId::SquashPicker,
            ScreenId::SquashMessageEditor,
            ScreenId::Confirm,
            ScreenId::Debugger,
        ];
        let names: std::collections::HashSet<&str> =
            screens.iter().map(ScreenId::as_str).collect();
        assert_eq!(names.len(), screens.len());
        assert_eq!(ScreenId::Debugger.to_string(), "debugger");
    }
}

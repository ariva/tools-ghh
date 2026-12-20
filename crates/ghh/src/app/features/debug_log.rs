//! The debug log (`F12`, `Ctrl+J`): the keys of its screen, and what
//! feeds it beside the events the features emit themselves: what a key
//! does, the messages of the status line, how long reading took.
//!
//! The events are kept by `events::EventBus`, which writes them to the log
//! file too.

use crate::app::App;
use crate::app::editor::line::{LineEdit, edit_line, insert_text};
use crate::app::features::repos::{grown_path, path_candidates, typed_path};
use crate::app::models::{ConfirmAction, ContextMenuAction, Mode};
use crate::events::stream::EventStream;
use crate::events::{ActionKind, AppEvent, EventTime, forget_timed, take_timed};
use crate::ui::helpers::{fit_path, short_path};
use crate::ui::screens::debugger::{event_line, event_visible, log_text};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::io::{self, Write};
use std::path::Path;
use std::time::{Duration, Instant};

/// Things that can be read in the background at the same time (see
/// `App::being_read`).
const READERS: usize = 14;

/// The screen of the debug log, and what was seen last of the things it
/// watches.
#[derive(Default)]
pub struct DebugLog {
    /// Words that must all appear in a row.
    pub filter: String,
    /// Cursor in `filter`, in characters.
    pub filter_cursor: usize,
    /// The filter is being typed into.
    pub filter_input: bool,
    /// "Save as": the path being typed and the cursor in it, in characters.
    pub save: Option<(String, usize)>,
    /// What the last key says under the list ("Copied ..."); beside the
    /// path of "Save as", why it cannot be saved there.
    pub said: Option<String>,
    /// `EventBus::emitted` when the list was drawn last.
    pub drawn: usize,
    /// `--debug-log`: every event goes there too.
    pub stream: Option<EventStream>,
    /// `EventBus::emitted` up to the last event given to `stream`.
    streamed: usize,
    /// The message of the status line, and that of staging, that are in
    /// the log already.
    logged: [Option<String>; 2],
    /// What is being read, and since when.
    reading: [Option<(String, Instant)>; READERS],
}

/// The name of the reading of the changes of an entry of the undo list.
pub(crate) const UNDO_CHANGES: &str = "changes of the undo entry";

/// The name of the reading of the changes of a commit.
pub(crate) fn changes_of(hash: &str) -> String {
    format!("changes of {}", &hash[..hash.len().min(7)])
}

/// A message that says something went wrong.
fn is_error(said: &str) -> bool {
    said.starts_with("Error") || said.starts_with("Commit error") || said.contains(" failed")
}

/// The timings taken for `--stats` as the debug log names them, and from
/// when on they are worth a row. `None`: a part of another one.
fn timing_row(name: &'static str) -> Option<(String, Duration)> {
    let ms = Duration::from_millis;
    let (text, least) = match name {
        "startup.history.total_worker" => ("the history: all commits", ms(0)),
        "startup.history.count_head" => ("the number of commits", ms(0)),
        "startup.history.commit_graph_warmup" => ("git's commit-graph file", ms(0)),
        "startup.history.chunk.first_page.worker" => ("the history: first page", ms(0)),
        // One per commit read ahead: the debug log has one row for all of them
        // (`report_preload`), and one for the commit that is waited for.
        "diff_preload.read" | "startup.diff_preload" => return None,
        "startup.session.restore_late" => ("views of the last session", ms(0)),
        "search.execute" => ("search", ms(1)),
        // Every two seconds as long as ghh runs: on a large repository it
        // would push everything else out.
        "watch.scan" => return None,
        _ if name.starts_with("startup.history.") || name.starts_with("search.") => return None,
        // Parts of a key or of a frame, which have their own time.
        _ => return Some((name.replace(['.', '_'], " "), ms(50))),
    };
    Some((text.to_string(), least))
}

impl App {
    // ── App impl: what is recorded ────────────────

    /// Text goes into a field of the screen: letters are no commands.
    fn text_is_typed(&self) -> bool {
        self.can_paste_here() || self.options_typing()
    }

    /// A key came: log it, with what it does as the help of the view says.
    /// Of typed text only the number of keys is kept. Not logged: the
    /// keys of the debug log itself (scrolling would fill it) and those of
    /// the shell (a password may be among them).
    pub(crate) fn log_key(&mut self, key: KeyEvent) {
        self.pending_perf_action = None;
        if self.debug_log_shown() || self.shell_shown() {
            return;
        }
        let screen = self.current_screen();
        let plain = !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        let text = matches!(key.code, KeyCode::Char(_) | KeyCode::Backspace | KeyCode::Delete);
        if plain && text && self.text_is_typed() {
            return self.event_bus.typed(1, screen);
        }
        let display = crate::events::format_key_event(key);
        let does = if is_debug_log_key(key) {
            Some("debug log".to_string())
        } else if self.context_menu.is_some() {
            Some("in the menu".to_string())
        } else if self.show_help {
            Some("in the help".to_string())
        } else {
            crate::app::features::help_search::what_key_does(self.mode(), self.show_commit_diff, &display)
        };
        self.event_bus.emit(AppEvent::KeyPress {
            display,
            click: false,
            screen,
            does,
            took: None,
            at: EventTime::now(),
        });
    }

    /// The key or click logged by `log_key` was handled; it came at
    /// `since`. The action it was named by for the statistics says more
    /// than the help: that knows "jump top / bottom" only.
    pub(crate) fn log_handled(&mut self, since: Instant) {
        // "enter refs" says less than "branches".
        let done = (self.pending_perf_action)
            .map(|name| name.rsplit('.').next().unwrap_or(name).replace('_', " "))
            .filter(|name| !name.starts_with("enter "));
        self.event_bus.finish_key(done, since.elapsed());
        self.log_status();
    }

    /// The messages on screen now, when they are others than those logged
    /// last. Called after each key and before each frame: a message is one
    /// event, however long it stays.
    pub fn log_status(&mut self) {
        let staging = match (self.mode(), self.staging.as_ref()) {
            (Mode::Staging, Some(staging)) => staging.refusal.as_ref().or(staging.status_msg.as_ref()),
            _ => None,
        };
        for (at, said) in [self.status_message.as_ref(), staging].into_iter().enumerate() {
            if self.debug_log.logged[at].as_ref() == said {
                continue;
            }
            self.debug_log.logged[at] = said.cloned();
            if let Some(text) = said.filter(|text| !text.is_empty()) {
                let error = is_error(text);
                self.event_bus.emit(AppEvent::Status { text: text.clone(), error, at: EventTime::now() });
            }
        }
    }

    /// The status line shows an older message again (the view it belongs
    /// to came back): no news for the log.
    pub(crate) fn status_is_old(&mut self) {
        self.debug_log.logged[0] = self.status_message.clone();
    }

    /// A timing taken for `--stats`, for the log.
    pub fn log_timing(&mut self, name: &'static str, took: Duration) {
        if let Some((text, least)) = timing_row(name)
            && took >= least
        {
            self.event_bus.timing(text, took);
        }
    }

    /// What is being read in the background now, each reader at its place.
    /// The first `DROPPED` are told to stop when something else is wanted.
    fn being_read(&self) -> [Option<String>; READERS] {
        let [preview, changes, merged, remote_tags] = self.side_refs().map(|refs| refs.being_read()).unwrap_or_default();
        let [entry, lost] = self.reflog.as_ref().map(|view| view.being_read()).unwrap_or_default();
        let undo = self.undo_view.as_ref().and_then(|view| view.changes_rx.as_ref());
        [
            preview,
            entry,
            changes,
            merged,
            remote_tags,
            lost,
            undo.map(|_| UNDO_CHANGES.into()),
            (self.compare.as_ref().filter(|view| view.facts_reading())).map(|_| "numbers of the comparison".into()),
            (self.staging.as_ref().filter(|staging| staging.refreshing)).map(|_| "uncommitted changes".into()),
            self.staging_job.as_ref().map(|job| job.doing()),
            self.net_job.as_ref().map(|job| job.label.clone()),
            self.file_search_job.as_ref().map(|job| job.kind().to_lowercase()),
            self.line_origin_job.as_ref().map(|job| format!("where {} comes from", job.what)),
            self.details_being_read().map(changes_of),
        ]
    }

    /// Once per turn of the main loop, and after a key: what began to be
    /// read is noted, what is there now is an event with the time it took:
    /// as its thread measured it (`events::timed`), else until it is seen
    /// here, up to one turn (50 ms) more.
    pub fn log_reading(&mut self) {
        const DROPPED: usize = 2;
        let now = self.being_read();
        let idle = now.iter().all(Option::is_none);
        for (at, now) in now.into_iter().enumerate() {
            let before = &mut self.debug_log.reading[at];
            if before.as_ref().map(|(what, _)| what) == now.as_ref() {
                continue;
            }
            let dropped = at < DROPPED && now.is_some();
            let ended = std::mem::replace(before, now.map(|what| (what, Instant::now())));
            if let Some((what, since)) = ended.filter(|_| !dropped) {
                let took = take_timed(&what).unwrap_or_else(|| since.elapsed());
                self.event_bus.timing(what, took);
            }
        }
        if idle {
            forget_timed();
        }
    }

    /// An entry of a menu is run.
    pub(crate) fn log_menu_entry(&mut self, action: ContextMenuAction) {
        if matches!(self.mode(), Mode::Debugger) {
            return;
        }
        // Without its key, which stands behind two blanks.
        let label = action.label(true);
        let label = label.split_once("  ").map_or(label, |(text, _)| text);
        self.event_bus.emit(AppEvent::Action {
            kind: ActionKind::Menu(label),
            screen: self.current_screen(),
            at: EventTime::now(),
        });
    }

    /// Give the events since the last call to `--debug-log`, as far as the
    /// settings show them. Called after each frame: by then a key has its
    /// time and a screen too. A run of typed keys waits until it is over,
    /// unless it is `all` there will be.
    pub fn stream_events(&mut self, all: bool) {
        let log = &mut self.debug_log;
        let Some(stream) = log.stream.as_mut() else {
            return;
        };
        let kept = self.event_bus.events();
        let new = (self.event_bus.emitted - log.streamed).min(kept.len());
        log.streamed = self.event_bus.emitted;
        for (left, event) in (0..new).rev().zip(kept.iter().skip(kept.len() - new)) {
            if left == 0 && !all && matches!(event, AppEvent::Typed { .. }) {
                log.streamed -= 1;
            } else if event_visible(event, self.trace_min_level, self.debug_show_events) {
                stream.send(&event_line(event, true));
            }
        }
        // The messages of the loading would write over it.
        if !self.history_loading
            && let Some(news) = stream.take_news()
        {
            self.status_message = Some(news);
        }
    }

    // ── App impl: the screen ────────────────

    /// The debug log is on screen, with its question over it or without.
    pub(crate) fn debug_log_shown(&self) -> bool {
        matches!(self.mode(), Mode::Debugger | Mode::Confirm(ConfirmAction::OverwriteLog { .. }, _))
    }

    /// Open the debug log over what is on screen, or close it and go back
    /// there.
    pub fn toggle_debugger(&mut self) {
        self.debug_log.filter_input = false;
        self.debug_log.save = None;
        self.debug_log.said = None;
        if matches!(self.mode(), Mode::Debugger) {
            self.nav.pop();
        } else {
            self.nav.push(Mode::Debugger);
            self.event_bus.jump_to_end();
        }
    }

    /// The filter of the debug log, or the path to save it at, is being
    /// typed.
    pub(crate) fn debug_log_typing(&self) -> bool {
        matches!(self.mode(), Mode::Debugger) && (self.debug_log.filter_input || self.debug_log.save.is_some())
    }

    /// Paste into the path to save at, or into the filter.
    pub(crate) fn paste_debug_log(&mut self, text: &str) {
        if let Some((path, cursor)) = self.debug_log.save.as_mut() {
            self.debug_log.said = None;
            return insert_text(path, cursor, text);
        }
        insert_text(&mut self.debug_log.filter, &mut self.debug_log.filter_cursor, text);
        self.event_bus.jump_to_end();
    }

    /// Take the filter off, the newest rows on screen.
    fn clear_debug_log_filter(&mut self) {
        self.debug_log.filter.clear();
        self.debug_log.filter_cursor = 0;
        self.event_bus.jump_to_end();
    }

    /// Ask where to save the events: a name in the home folder is offered.
    fn ask_where_to_save(&mut self) {
        if log_text(self).is_empty() {
            self.debug_log.said = Some("No events to save.".into());
            return;
        }
        let now = chrono::Local::now().format("%Y%m%d-%H%M");
        let path = format!("~/ghh-debug-{}-{now}.txt", self.repo_name);
        let cursor = path.chars().count();
        self.debug_log.save = Some((path, cursor));
    }

    /// Keys while the path of "Save as" is typed.
    fn handle_debug_log_path(&mut self, key: KeyEvent) {
        let Some((text, cursor)) = self.debug_log.save.as_mut() else {
            return;
        };
        match key.code {
            KeyCode::Esc => self.debug_log.save = None,
            KeyCode::Enter => {
                let path = typed_path(text.trim(), &self.repo_path);
                self.save_debug_log(&path, false);
            }
            KeyCode::Tab => match grown_path(text, &path_candidates(text, &self.repo_path)) {
                Some(grown) => {
                    *cursor = grown.chars().count();
                    *text = grown;
                }
                None => self.debug_log.said = Some("No folder to complete.".into()),
            },
            _ => {
                edit_line(text, cursor, key);
            }
        }
    }

    /// Write the listed events to `path`, a line each, as `y` copies them.
    /// A file that is there is asked about first, unless it may be
    /// overwritten (`overwrite`). When it fails the path stays to be mended.
    pub(crate) fn save_debug_log(&mut self, path: &Path, overwrite: bool) {
        let text = log_text(self) + "\n";
        let write = || {
            // A pipe without a reader would hold up the program.
            if std::fs::metadata(path).is_ok_and(|meta| !meta.is_file()) {
                return Err(io::Error::other("not a file"));
            }
            let mut options = std::fs::OpenOptions::new();
            options.write(true);
            match overwrite {
                true => options.create(true).truncate(true),
                false => options.create_new(true),
            };
            options.open(path)?.write_all(text.as_bytes())
        };
        self.debug_log.said = Some(match write() {
            Ok(()) => {
                self.debug_log.save = None;
                let count = text.lines().count();
                let events = if count == 1 { "event" } else { "events" };
                // Whole at 80 columns: a long path keeps its end.
                let path = fit_path(&short_path(&path.to_string_lossy()), 55);
                format!("Saved {count} {events} to {path}")
            }
            Err(error) if !overwrite && error.kind() == io::ErrorKind::AlreadyExists => {
                self.nav.push(Mode::Confirm(ConfirmAction::OverwriteLog { path: path.to_path_buf() }, false));
                return;
            }
            Err(error) => match error.kind() {
                io::ErrorKind::NotFound => "No such folder.".into(),
                io::ErrorKind::PermissionDenied => "No permission to write there.".into(),
                _ => format!("Not saved: {error}"),
            },
        });
    }

    /// Rows one page key scrolls the log by; 10 when the screen size is
    /// not known yet, never less than 1.
    fn debugger_page_rows() -> usize {
        Self::screen_area().map_or(10, |area| usize::from(area.height.saturating_sub(5)).max(1))
    }

    /// Keys of the debug log: `/` filters, Esc / Backspace take the filter
    /// off, then close it (as the key that opened it, taken in
    /// `handle_key`). Returns `true` to quit.
    pub(crate) fn handle_debugger(&mut self, key: KeyEvent) -> bool {
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return true;
        }
        self.debug_log.said = None;
        if self.debug_log.save.is_some() {
            self.handle_debug_log_path(key);
            return false;
        }
        if self.debug_log.filter_input {
            match key.code {
                KeyCode::Enter | KeyCode::Down | KeyCode::Up => self.debug_log.filter_input = false,
                KeyCode::Esc => {
                    self.debug_log.filter_input = false;
                    self.clear_debug_log_filter();
                }
                _ => {
                    let log = &mut self.debug_log;
                    if edit_line(&mut log.filter, &mut log.filter_cursor, key) == LineEdit::Changed {
                        self.event_bus.jump_to_end();
                    }
                }
            }
            return false;
        }
        match key.code {
            KeyCode::Char('q') => return true,
            KeyCode::Esc | KeyCode::Backspace if !self.debug_log.filter.is_empty() => self.clear_debug_log_filter(),
            KeyCode::Esc | KeyCode::Backspace => self.toggle_debugger(),
            KeyCode::Char('/') => {
                self.debug_log.filter_input = true;
                self.debug_log.filter_cursor = self.debug_log.filter.chars().count();
            }
            KeyCode::Down | KeyCode::Char('j') => self.event_bus.scroll_down(),
            KeyCode::Up | KeyCode::Char('k') => self.event_bus.scroll_up(),
            // A page is the rows the list shows (title, hint, two borders
            // off the screen height), less one so a line carries over.
            KeyCode::PageUp | KeyCode::Char('P') => {
                self.event_bus.scroll_page(Self::debugger_page_rows(), true)
            }
            KeyCode::PageDown | KeyCode::Char('p') => {
                self.event_bus.scroll_page(Self::debugger_page_rows(), false)
            }
            KeyCode::Char('g') | KeyCode::Home => self.event_bus.scroll_to_start(),
            KeyCode::Char('G') | KeyCode::End => self.event_bus.jump_to_end(),
            KeyCode::Char('c') => {
                self.stream_events(true);
                self.event_bus.clear();
            }
            KeyCode::Char('w') => self.ask_where_to_save(),
            KeyCode::Char('y') => {
                let text = log_text(self);
                if text.is_empty() {
                    self.debug_log.said = Some("No events to copy.".into());
                } else {
                    // The status line belongs to the view under this one.
                    let kept = self.status_message.take();
                    self.copy_text(&text, "the events");
                    self.debug_log.said = std::mem::replace(&mut self.status_message, kept);
                }
            }
            KeyCode::Char('.') => self.open_debugger_menu(1, 2),
            _ => {}
        }
        false
    }

    /// The menu of the debug log at cell (`x`, `y`): its keys.
    pub(crate) fn open_debugger_menu(&mut self, x: u16, y: u16) {
        use ContextMenuAction as Entry;
        self.open_context_menu(
            x,
            y,
            vec![
                Entry::key("Find in the log\u{2026}  /", KeyCode::Char('/'), "copy"),
                Entry::key("Copy the events  y", KeyCode::Char('y'), "copy"),
                Entry::key("Save the events as\u{2026}  w", KeyCode::Char('w'), "copy"),
                Entry::danger_key("Clear the events  c", KeyCode::Char('c'), "clears"),
            ],
        );
    }
}

/// The key of the debug log: `F12`, also while text is typed. `Ctrl+J` and
/// `Ctrl+Shift+J` do the same where nothing is typed, for terminals that
/// keep `F12` to themselves; one without the kitty keyboard protocol
/// cannot tell the two apart anyway.
pub(crate) fn is_debug_log_key(key: KeyEvent) -> bool {
    key.code == KeyCode::F(12)
        || (matches!(key.code, KeyCode::Char('j' | 'J')) && key.modifiers.contains(KeyModifiers::CONTROL))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::features::commit_list::testing::{app_with, linear, press, press_all};

    /// Every event as `kind: text`, without the screen it was on.
    fn log(app: &App) -> Vec<String> {
        app.event_bus.events().iter().map(|event| format!("{}: {}", event.kind(), event.text(false))).collect()
    }

    fn app(name: &str) -> App {
        let mut app = app_with(linear(3), name);
        app.status_message = None;
        app.log_status();
        app.log_reading();
        app.event_bus.clear();
        app
    }

    /// `F12` works also while text is typed, where `Ctrl+J` does not, and
    /// gives the text back as it was.
    #[test]
    fn f12_opens_the_log_also_from_a_text_field() {
        let mut app = app("log-f12");
        press_all(&mut app, &[KeyCode::Char('/'), KeyCode::Char('f')]);
        app.process_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL));
        assert!(matches!(app.mode(), Mode::Search), "Ctrl+J is not for a text field");
        press(&mut app, KeyCode::F(12));
        assert!(matches!(app.mode(), Mode::Debugger));
        press(&mut app, KeyCode::F(12));
        assert!(matches!(app.mode(), Mode::Search));
        press(&mut app, KeyCode::Esc);
        press_all(&mut app, &[KeyCode::F(12), KeyCode::Char('/'), KeyCode::F(12), KeyCode::F(12)]);
        assert!(!app.debug_log_typing(), "opened again, the filter is not being typed");
    }

    /// What is typed into a text field is counted, never kept: the log
    /// file would have it.
    #[test]
    fn typed_text_is_only_counted() {
        let mut app = app("log-typed");
        press(&mut app, KeyCode::Char('/'));
        press_all(&mut app, &"secret".chars().map(KeyCode::Char).collect::<Vec<_>>());
        press(&mut app, KeyCode::Backspace);
        app.handle_paste("word".into());
        press(&mut app, KeyCode::Esc);
        let log = log(&app);
        assert!(log[0].starts_with("key: /"), "{log:?}");
        assert!(log.contains(&"typed: 11 keys typed".to_string()), "{log:?}");
        assert!(!log.iter().any(|line| line.contains("secret") || line.contains("word")), "{log:?}");
    }

    /// A key is logged with what it does: by the name of the action where
    /// there is one, else in the words of the help; and with its time.
    #[test]
    fn keys_say_what_they_do() {
        let mut app = app("log-does");
        press_all(&mut app, &[KeyCode::Char('j'), KeyCode::Char('x')]);
        let what = |app: &App, at: usize| app.event_bus.events()[at].text(false);
        assert_eq!(what(&app, 0), "j          move down");
        assert!(app.event_bus.events()[0].took().is_some());
        use crate::app::features::help_search::what_key_does;
        let does = |mode: &Mode, key: &str| what_key_does(mode, true, key);
        assert_eq!(does(&Mode::Normal, "PageDown").as_deref(), Some("page down"));
        assert_eq!(does(&Mode::Normal, "b").as_deref(), Some("branches"));
        assert_eq!(does(&Mode::Refs, "3").as_deref(), Some("tags"), "the help says it");
        assert_eq!(does(&Mode::Reflog, "N").as_deref(), Some("the reflog of the next ref"), "no match there");
        assert_eq!(does(&Mode::Staging, "Enter"), None, "depends on the row");
        assert_eq!(does(&Mode::Debugger, "c").as_deref(), Some("clear the log"));
        assert_eq!(does(&Mode::Debugger, "Ctrl+x"), None);
    }

    /// A message is one event however many frames show it; the same one
    /// coming back with its view is not a new one.
    #[test]
    fn a_status_message_is_logged_once() {
        let mut app = app("log-status");
        app.status_message = Some("No remote is configured.".into());
        app.log_status();
        app.log_status();
        app.status_message = Some("Fetch failed, nothing changed: https://me:secret@host/x".into());
        app.log_status();
        let said = ["status: No remote is configured.", "error: Fetch failed, nothing changed: https://***@host/x"];
        assert_eq!(log(&app), said);
        // To the options and back: the list says the same again.
        press_all(&mut app, &[KeyCode::Char('o'), KeyCode::Esc]);
        assert!(app.status_message.as_ref().is_some_and(|text| text.starts_with("Fetch failed")));
        app.log_status();
        assert_eq!(log(&app).iter().filter(|line| line.contains("Fetch failed")).count(), 1);
    }

    /// What is read in the background is an event when it is there, with
    /// its time; a preview nobody waited for is none.
    #[test]
    fn reading_is_logged_when_it_ended() {
        let mut app = app("log-reading");
        let since = Instant::now() - Duration::from_millis(40);
        app.debug_log.reading[12] = Some(("where line 3 comes from".into(), since));
        app.log_reading();
        assert_eq!(log(&app), ["load: where line 3 comes from"]);
        assert!(app.event_bus.events()[0].took().is_some_and(|took| took >= Duration::from_millis(40)));
        app.log_reading();
        assert_eq!(app.event_bus.events().len(), 1, "once");
        // The time its thread measured says more than when it was seen.
        app.debug_log.reading[12] = Some(("two parts".into(), since));
        crate::events::note_timed("two parts".into(), Duration::from_millis(2));
        crate::events::note_timed("two parts".into(), Duration::from_millis(3));
        app.log_reading();
        assert_eq!(app.event_bus.events()[1].took(), Some(Duration::from_millis(5)));
    }

    /// The timings for `--stats`: plain names, and no row for the parts of
    /// something or for what was too short to notice.
    #[test]
    fn timings_worth_a_row_are_logged() {
        let mut app = app("log-timings");
        let ms = Duration::from_millis;
        app.log_timing("search.execute", ms(12));
        app.log_timing("search.code", ms(12));
        app.log_timing("watch.scan", ms(200));
        app.log_timing("diff_preload.read", ms(150));
        app.log_timing("commit_list.toggle_collapse", ms(60));
        assert_eq!(log(&app), ["load: search", "load: commit list toggle collapse"]);
    }

    /// An entry of a menu is logged by its text, a click by its place.
    #[test]
    fn menu_entries_are_logged() {
        let mut app = app("log-menu");
        press_all(&mut app, &[KeyCode::Char('.'), KeyCode::Enter]);
        let log = log(&app);
        assert!(log.iter().any(|line| line.starts_with("action: menu: ") && !line.contains("  ")), "{log:?}");
    }

    /// `w` saves what is listed, as `y` copies it. A wrong path stays to be
    /// mended, and a file that is there is kept unless Yes is said.
    #[test]
    fn events_are_saved_to_a_file() {
        let mut app = app("log-save");
        let dir = std::env::temp_dir().join(format!("ghh-log-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("my log.txt");
        let _ = std::fs::remove_file(&file);
        press(&mut app, KeyCode::F(12));
        app.event_bus.clear();
        press(&mut app, KeyCode::Char('w'));
        assert_eq!(app.debug_log.said.as_deref(), Some("No events to save."));
        app.event_bus.timing("commits of main", Duration::from_millis(3));
        app.event_bus.timing("other", Duration::from_millis(3));
        app.debug_log.filter = "main".into();

        let save_at = |app: &mut App, path: &str| {
            press(app, KeyCode::Char('w'));
            assert!(app.debug_log.save.as_ref().unwrap().0.starts_with("~/ghh-debug-"));
            app.debug_log.save = Some((String::new(), 0));
            app.handle_paste(path.into());
            press(app, KeyCode::Enter);
        };
        save_at(&mut app, "/no/such/folder/log");
        assert_eq!(app.debug_log.said.as_deref(), Some("No such folder."));
        press(&mut app, KeyCode::Esc);
        assert!(app.debug_log.save.is_none() && matches!(app.mode(), Mode::Debugger), "Esc ends the typing only");
        save_at(&mut app, dir.to_str().unwrap());
        assert_eq!(app.debug_log.said.as_deref(), Some("Not saved: not a file"));
        press(&mut app, KeyCode::Esc);

        save_at(&mut app, file.to_str().unwrap());
        assert!(app.debug_log.said.as_ref().unwrap().starts_with("Saved 1 event to "), "{:?}", app.debug_log.said);
        let saved = std::fs::read_to_string(&file).unwrap();
        assert!(saved.ends_with("3.0 ms load    commits of main\n"), "{saved}");
        assert_eq!(saved.trim_end(), log_text(&app));

        // Enter on the question is No.
        std::fs::write(&file, "mine").unwrap();
        save_at(&mut app, file.to_str().unwrap());
        assert!(matches!(app.mode(), Mode::Confirm(ConfirmAction::OverwriteLog { .. }, false)));
        press(&mut app, KeyCode::Enter);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "mine");
        assert!(app.debug_log_typing(), "another name can be typed");
        press_all(&mut app, &[KeyCode::Enter, KeyCode::Char('y')]);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), saved);
        assert!(matches!(app.mode(), Mode::Debugger) && !app.debug_log_typing());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `--debug-log` gets every event once, whole: typed keys as one line
    /// when they are over, and what `c` takes off the screen too.
    #[test]
    fn every_event_is_streamed_once() {
        let mut app = app("log-stream");
        let file = std::env::temp_dir().join(format!("ghh-log-stream-{}", std::process::id()));
        app.debug_log.stream = Some(EventStream::open(file.to_str().unwrap()).unwrap());
        app.debug_log.streamed = app.event_bus.emitted;
        app.event_bus.timing("one", Duration::from_millis(1));
        app.stream_events(false);
        for _ in 0..2 {
            app.event_bus.typed(1, crate::events::ScreenId::Staging);
            app.stream_events(false);
        }
        app.event_bus.timing("two", Duration::from_millis(2));
        app.event_bus.trace("below the level of the settings");
        app.stream_events(false);
        app.event_bus.timing("three", Duration::from_millis(3));
        press_all(&mut app, &[KeyCode::F(12), KeyCode::Char('c')]);
        app.event_bus.timing("four", Duration::from_millis(4));
        app.event_bus.typed(1, crate::events::ScreenId::Staging);
        app.stream_events(true);
        app.debug_log.stream.take().unwrap().finish();
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        // Behind the day, the time of day and the time taken.
        let what: Vec<&str> = text.lines().map(|line| line[33..].trim()).filter(|line| !line.starts_with("key") && !line.starts_with("screen")).collect();
        let typed = |keys: &str| format!("typed   Staging         {keys} typed");
        assert_eq!(what, ["load    one", &typed("2 keys"), "load    two", "load    three", "load    four", &typed("1 key")]);
        assert!(text.starts_with("20"), "with the day: {text}");
    }
}

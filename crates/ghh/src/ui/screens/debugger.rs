//! Debugger screen (Ctrl+J or Ctrl+Shift+J): the log of the event bus — key presses, screen
//! changes, actions and traces — newest last, filtered by the `debug`
//! settings.

use crate::app::App;
use crate::events::models::AppEvent;
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, Paragraph},
};

/// The debugger's display gate (settings `debug`): traces below the minimum
/// level are hidden; app events (KEY/SCRN/ACT) ride the show_events switch.
fn event_visible(ev: &AppEvent, min: crate::events::TraceLevel, show_events: bool) -> bool {
    match ev {
        AppEvent::Trace { level, .. } => *level >= min,
        _ => show_events,
    }
}

/// The debugger takes the whole screen: title with its keys, the event
/// log, and a status row saying which events of how many are shown.
/// The events the list holds (all of them, not only the rows on screen),
/// oldest first, a line each as the list shows it.
pub(crate) fn log_text(app: &App) -> String {
    (app.event_bus.events().iter())
        .filter(|ev| event_visible(ev, app.trace_min_level, app.debug_show_events))
        .map(|ev| format!("{} [{}] {}", &ev.at().local[11..], ev.type_tag(), ev.description()))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn render_debugger(frame: &mut Frame, app: &mut App) {
    let area = frame.area();

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // title bar
            Constraint::Min(3),    // event log
            Constraint::Length(1), // status / hint
        ])
        .split(area);

    // ── Title ────────────────────────────────────────────────────────────────
    let title = Paragraph::new(
        "DEBUGGER  \u{2502}  j/k \u{2191}\u{2193}: scroll  \u{2502}  PgUp/PgDn p/P: page  \u{2502}  g/G: top/bottom  \u{2502}  c: clear  \u{2502}  Esc/Backspace/Ctrl+J: close",
    )
    .style(Style::default().fg(Color::Magenta).add_modifier(Modifier::BOLD))
    .alignment(ratatui::layout::Alignment::Center);
    frame.render_widget(title, chunks[0]);

    // ── Event list ────────────────────────────────────────────────────────────
    let bus = &app.event_bus;
    let events: Vec<&AppEvent> = bus
        .events()
        .iter()
        .filter(|ev| event_visible(ev, app.trace_min_level, app.debug_show_events))
        .collect();
    let total = events.len();
    let list_height = chunks[1].height.saturating_sub(2) as usize; // minus borders

    // `bus.scroll` counts rows back from the newest event: 0 shows the
    // latest. A scroll beyond the log stops at the oldest event.
    let start = total.saturating_sub(list_height).saturating_sub(bus.scroll);

    let items: Vec<ListItem<'static>> = events
        .iter()
        .skip(start)
        .take(list_height)
        .map(|ev| {
            // Show "HH:MM:SS" from the local wall-clock string.
            let time_str = &ev.at().local[11..]; // slice off "YYYY-MM-DD "
            let tag = ev.type_tag();
            let desc = ev.description();

            let (tag_color, desc_color) = match ev {
                AppEvent::KeyPress { .. } => (crate::ui::helpers::MUTED, Color::Gray),
                AppEvent::ScreenChange { .. } => (Color::Cyan, Color::White),
                AppEvent::Action { .. } => (Color::Yellow, Color::White),
                AppEvent::Trace { level, .. } => {
                    use crate::events::models::TraceLevel;
                    let c = match level {
                        TraceLevel::Trace => Color::Cyan,
                        TraceLevel::Debug => Color::Blue,
                        TraceLevel::Info => Color::White,
                        TraceLevel::Warn => Color::Yellow,
                        TraceLevel::Error => Color::Red,
                    };
                    (c, c)
                }
            };

            let line = Line::from(vec![
                Span::styled(
                    format!("{} ", time_str),
                    Style::default().fg(crate::ui::helpers::MUTED),
                ),
                Span::styled(
                    format!("[{tag}]"),
                    Style::default().fg(tag_color).add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
                Span::styled(desc, Style::default().fg(desc_color)),
            ]);
            ListItem::new(line)
        })
        .collect();

    let level_tag = match app.trace_min_level {
        crate::events::TraceLevel::Trace => String::new(), // default: show all
        min => format!(" traces {}+ ", min.setting_str()),
    };
    let block = Block::default()
        .title(format!(" Events ({total}){level_tag}"))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(crate::ui::helpers::MUTED));

    frame.render_widget(List::new(items).block(block), chunks[1]);

    // ── Status bar ───────────────────────────────────────────────────────────
    let showing_end = (start + list_height).min(total);
    let status = if total == 0 {
        "No events yet. Interact with the app to generate events.".to_string()
    } else {
        format!(
            "Showing {}-{} of {}  \u{2502}  G: latest  g: oldest",
            start + 1,
            showing_end,
            total
        )
    };
    let rest = super::details::render_repo_name(frame, app, chunks[2], false);
    frame.render_widget(
        Paragraph::new(status).style(Style::default().fg(crate::ui::helpers::MUTED)),
        rest,
    );

    // Keep the scroll at what was drawn: `g` and `k` may leave it far
    // beyond the oldest event, and `j` / PgDn would then count down from
    // there without moving the view.
    app.event_bus.scroll = app
        .event_bus
        .scroll
        .min(total.saturating_sub(list_height));
}

#[cfg(test)]
mod tests {
    use super::event_visible;
    use crate::events::models::{AppEvent, EventTime, ScreenId, TraceLevel};

    fn trace(level: TraceLevel) -> AppEvent {
        AppEvent::Trace {
            level,
            msg: "m".into(),
            at: EventTime::now(),
        }
    }

    /// min INFO: Info/Warn/Error traces show, Trace/Debug hide. App events
    /// ride the show_events switch, independent of the level. Defaults
    /// (TRACE + events on) show everything.
    #[test]
    fn display_gate_filters_traces_by_level_and_events_by_switch() {
        let min = TraceLevel::Info;
        assert!(!event_visible(&trace(TraceLevel::Trace), min, true));
        assert!(!event_visible(&trace(TraceLevel::Debug), min, true));
        assert!(event_visible(&trace(TraceLevel::Info), min, true));
        assert!(event_visible(&trace(TraceLevel::Error), min, true));
        let key = AppEvent::KeyPress {
            display: "j".into(),
            screen: ScreenId::CommitList,
            at: EventTime::now(),
        };
        assert!(
            event_visible(&key, TraceLevel::Error, true),
            "level never hides events"
        );
        assert!(
            !event_visible(&key, TraceLevel::Trace, false),
            "switch hides events"
        );
        assert!(
            event_visible(&trace(TraceLevel::Error), min, false),
            "switch spares traces"
        );
        for level in [TraceLevel::Trace, TraceLevel::Debug, TraceLevel::Error] {
            assert!(
                event_visible(&trace(level), TraceLevel::Trace, true),
                "default shows all"
            );
        }
    }
}

// ── Tests: the drawn screen ──────────────────────────────────────────────────

#[cfg(test)]
mod drawing_tests {
    use crate::app::App;
    use crate::app::features::commit_list::testing::{app_with, linear, screen};
    use crate::app::models::Mode;
    use crate::events::models::{ActionKind, AppEvent, EventTime, ScreenId, TraceLevel};

    /// An app with the debugger open over an empty log.
    fn debugger(name: &str) -> App {
        let mut app = app_with(linear(3), name);
        app.event_bus.clear();
        app.nav.push(Mode::Debugger);
        app
    }

    /// Adds a trace of `level` to the log.
    fn trace(app: &mut App, level: TraceLevel, msg: &str) {
        app.event_bus.trace_level(level, msg);
    }

    /// Adds a key press on the commit list to the log.
    fn key_event(app: &mut App, display: &str) {
        app.event_bus.emit(AppEvent::KeyPress {
            display: display.into(),
            screen: ScreenId::CommitList,
            at: EventTime::now(),
        });
    }

    /// The log rows of a drawn screen: what is between the two borders.
    fn log_rows(rows: &[String]) -> Vec<String> {
        rows[2..rows.len() - 2]
            .iter()
            .map(|row| row.trim_matches(|c| c == '│' || c == ' ').to_string())
            .filter(|row| !row.is_empty())
            .collect()
    }

    /// No events: the status row says how to get some; the title row lists
    /// every key of the screen.
    #[test]
    fn empty_log_says_so_and_the_title_names_the_keys() {
        let mut app = debugger("dbg-empty");
        let rows = screen(&mut app, 120, 12);
        for hint in [
            "DEBUGGER",
            "j/k ↑↓: scroll",
            "PgUp/PgDn p/P: page",
            "g/G: top/bottom",
            "c: clear",
            "Esc/Backspace/Ctrl+J: close",
        ] {
            assert!(rows[0].contains(hint), "{hint:?} not in {:?}", rows[0]);
        }
        assert!(rows[1].contains(" Events (0)"), "{:?}", rows[1]);
        assert!(log_rows(&rows).is_empty());
        assert!(
            rows[11].starts_with(&crate::ui::screens::details::named(&app, "No events yet. Interact with the app to generate events.")),
            "{:?}",
            rows[11]
        );
    }

    /// The whole screen is the debugger: nothing of the commit list behind.
    #[test]
    fn debugger_takes_the_whole_screen() {
        let mut app = debugger("dbg-whole");
        let text = screen(&mut app, 120, 12).join("\n");
        assert!(!text.contains("subject-0") && !text.contains("Commits"));
    }

    /// A row is the time of day, the tag of the event and its description;
    /// the newest event is the last row.
    #[test]
    fn rows_show_time_tag_and_description_newest_last() {
        let mut app = debugger("dbg-rows");
        key_event(&mut app, "j");
        app.event_bus.emit(AppEvent::ScreenChange {
            from: ScreenId::CommitList,
            to: ScreenId::Staging,
            at: EventTime::now(),
        });
        app.event_bus.emit(AppEvent::Action {
            kind: ActionKind::CommitCreated,
            screen: ScreenId::Staging,
            at: EventTime::now(),
        });
        trace(&mut app, TraceLevel::Error, "it broke");
        let rows = screen(&mut app, 120, 12);
        assert!(rows[1].contains(" Events (4)"), "{:?}", rows[1]);
        let log = log_rows(&rows);
        assert_eq!(log.len(), 4);
        let time = &app.event_bus.events()[0].at().local[11..];
        assert!(log[0].starts_with(&format!("{time} [KEY ] commit-list")));
        assert!(log[0].ends_with(" j"), "{:?}", log[0]);
        assert!(log[1].contains("[SCRN] commit-list → staging"), "{:?}", log[1]);
        assert!(log[2].contains("[ACT ] staging") && log[2].ends_with("commit-created"));
        assert!(log[3].ends_with("[TRC ] [ERR] it broke"), "{:?}", log[3]);
        assert!(rows[11].starts_with(&crate::ui::screens::details::named(&app, "Showing 1-4 of 4")), "{:?}", rows[11]);
        assert!(rows[11].contains("G: latest  g: oldest"));
    }

    /// Each kind of row has its colour; a trace takes the colour of its level.
    #[test]
    fn rows_are_coloured_by_kind_and_level() {
        use crate::app::features::commit_list::testing::draw;
        use ratatui::style::Color;
        let mut app = debugger("dbg-colours");
        app.trace_min_level = TraceLevel::Trace;
        key_event(&mut app, "j");
        for level in [
            TraceLevel::Trace,
            TraceLevel::Debug,
            TraceLevel::Info,
            TraceLevel::Warn,
            TraceLevel::Error,
        ] {
            trace(&mut app, level, "m");
        }
        let buffer = draw(&mut app, 120, 12);
        // Row y: the colour of the `[` that opens the tag (after "HH:MM:SS ").
        let tag_colour = |y: u16| buffer[(10, y)].fg;
        assert_eq!(buffer[(10, 2)].symbol(), "[");
        assert_eq!(tag_colour(2), crate::ui::helpers::MUTED, "key press");
        assert_eq!(tag_colour(3), Color::Cyan, "trace");
        assert_eq!(tag_colour(4), Color::Blue, "debug");
        assert_eq!(tag_colour(5), Color::White, "info");
        assert_eq!(tag_colour(6), Color::Yellow, "warn");
        assert_eq!(tag_colour(7), Color::Red, "error");
        assert_eq!(buffer[(1, 2)].fg, crate::ui::helpers::MUTED, "the time");
    }

    /// Setting `debug.log_level`: traces under the level are not drawn and
    /// not counted; the title of the list names the level.
    #[test]
    fn traces_under_the_minimum_level_are_not_drawn() {
        let mut app = debugger("dbg-level");
        trace(&mut app, TraceLevel::Debug, "quiet-detail");
        trace(&mut app, TraceLevel::Info, "worth-knowing");
        trace(&mut app, TraceLevel::Error, "it-broke");
        assert_eq!(app.trace_min_level, TraceLevel::Info, "the default");
        let rows = screen(&mut app, 120, 12);
        let text = rows.join("\n");
        assert!(!text.contains("quiet-detail"));
        assert!(text.contains("worth-knowing") && text.contains("it-broke"));
        assert!(rows[1].contains(" Events (2) traces INFO+ "), "{:?}", rows[1]);

        app.trace_min_level = TraceLevel::Error;
        let rows = screen(&mut app, 120, 12);
        assert_eq!(log_rows(&rows).len(), 1);
        assert!(rows[1].contains(" Events (1) traces ERROR+ "), "{:?}", rows[1]);

        // TRACE shows everything: no level in the title.
        app.trace_min_level = TraceLevel::Trace;
        let rows = screen(&mut app, 120, 12);
        assert!(rows.join("\n").contains("quiet-detail"));
        assert!(rows[1].contains(" Events (3)") && !rows[1].contains("traces"));
    }

    /// Setting `debug.log_events: false`: key presses, screen changes and
    /// actions are not drawn; traces still are.
    #[test]
    fn app_events_are_hidden_when_show_events_is_off() {
        let mut app = debugger("dbg-events");
        key_event(&mut app, "PRESSED-KEY");
        trace(&mut app, TraceLevel::Warn, "a-warning");
        assert!(app.debug_show_events, "the default");
        assert!(screen(&mut app, 120, 12).join("\n").contains("PRESSED-KEY"));

        app.debug_show_events = false;
        let rows = screen(&mut app, 120, 12);
        let text = rows.join("\n");
        assert!(!text.contains("PRESSED-KEY") && text.contains("a-warning"));
        assert!(rows[1].contains(" Events (1)"), "{:?}", rows[1]);
        assert!(rows[11].starts_with(&crate::ui::screens::details::named(&app, "Showing 1-1 of 1")));
    }

    /// More events than rows: the newest are shown; scrolling back shows
    /// older ones, and stops at the oldest however far it is scrolled.
    #[test]
    fn scrolled_log_shows_older_events_and_stops_at_the_oldest() {
        let mut app = debugger("dbg-scroll");
        for i in 0..20 {
            trace(&mut app, TraceLevel::Info, &format!("event-{i:02}"));
        }
        // 12 rows: title, border, 8 log rows, border, status.
        let rows = screen(&mut app, 120, 12);
        let log = log_rows(&rows);
        assert_eq!(log.len(), 8);
        assert!(log[0].ends_with("event-12") && log[7].ends_with("event-19"));
        assert!(rows[11].starts_with(&crate::ui::screens::details::named(&app, "Showing 13-20 of 20")), "{:?}", rows[11]);

        app.event_bus.scroll = 5;
        let rows = screen(&mut app, 120, 12);
        let log = log_rows(&rows);
        assert!(log[0].ends_with("event-07") && log[7].ends_with("event-14"));
        assert!(rows[11].starts_with(&crate::ui::screens::details::named(&app, "Showing 8-15 of 20")), "{:?}", rows[11]);

        app.event_bus.scroll_to_start();
        let rows = screen(&mut app, 120, 12);
        let log = log_rows(&rows);
        assert!(log[0].ends_with("event-00") && log[7].ends_with("event-07"));
        assert!(rows[11].starts_with(&crate::ui::screens::details::named(&app, "Showing 1-8 of 20")), "{:?}", rows[11]);
    }

    /// `g` shows the oldest events; the next `j` moves one row towards the
    /// newest, as it does anywhere else in the log.
    #[test]
    fn scrolling_down_from_the_oldest_event_moves_the_view() {
        use crate::app::features::commit_list::testing::press;
        use crossterm::event::KeyCode;
        let mut app = debugger("dbg-scroll-from-top");
        for i in 0..20 {
            trace(&mut app, TraceLevel::Info, &format!("event-{i:02}"));
        }
        screen(&mut app, 120, 12);
        press(&mut app, KeyCode::Char('g'));
        assert!(log_rows(&screen(&mut app, 120, 12))[0].ends_with("event-00"));
        press(&mut app, KeyCode::Char('j'));
        assert!(
            log_rows(&screen(&mut app, 120, 12))[0].ends_with("event-01"),
            "j after g must show one newer row"
        );
    }
}

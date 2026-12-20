//! The debug log (`F12` or `Ctrl+J`): the events of the bus, newest last —
//! keys and what they did, screens, status messages, what was read and how
//! long it took, traces. The `debug` settings and `/` pick the rows.

use crate::app::App;
use crate::app::features::search::match_ranges;
use crate::events::{AppEvent, SLOW, TraceLevel, took_text};
use crate::ui::helpers::{MUTED, cursor_spans, display_glyph, highlight_spans, truncate};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Margin},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, Borders, Clear, List, ListItem, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState,
    },
};

/// Columns of the time of day and of the kind, a blank after each.
const CLOCK_WIDTH: usize = 13;
const KIND_WIDTH: usize = 8;
/// Columns of the time taken, right after the time of day; a blank follows.
const TOOK_WIDTH: usize = 8;
/// From this width on a key names the screen it was pressed on.
const WITH_SCREEN: u16 = 100;

/// The display gate of the settings `debug`: traces below the minimum
/// level are hidden; every other event rides the show_events switch.
pub(crate) fn event_visible(ev: &AppEvent, min: TraceLevel, show_events: bool) -> bool {
    match ev {
        AppEvent::Trace { level, .. } => *level >= min,
        _ => show_events,
    }
}

/// An event took long enough to say so.
fn is_slow(ev: &AppEvent) -> bool {
    ev.took().is_some_and(|took| took >= SLOW)
}

/// An event as one line of text, in the columns of the list. `with_date`:
/// the day too, for a file that is written over days.
pub(crate) fn event_line(ev: &AppEvent, with_date: bool) -> String {
    let took = ev.took().map(took_text).unwrap_or_default();
    let at = if with_date { &ev.at().local } else { ev.at().clock() };
    format!("{at} {took:>TOOK_WIDTH$} {:<KIND_WIDTH$}{}", ev.kind(), ev.text(true))
}

/// The events the list holds (all of them, not only the rows on screen),
/// oldest first: those the settings show that have every word of the filter.
fn listed(app: &App) -> Vec<&AppEvent> {
    let filter = app.debug_log.filter.to_lowercase();
    let words: Vec<&str> = filter.split_whitespace().collect();
    (app.event_bus.events().iter())
        .filter(|ev| event_visible(ev, app.trace_min_level, app.debug_show_events))
        .filter(|ev| {
            words.is_empty() || {
                // `slow` finds what took long.
                let slow = if is_slow(ev) { " slow" } else { "" };
                let line = event_line(ev, false).to_lowercase() + slow;
                words.iter().all(|word| line.contains(word))
            }
        })
        .collect()
}

/// The listed events as text, a line each.
pub(crate) fn log_text(app: &App) -> String {
    listed(app).into_iter().map(|ev| event_line(ev, false)).collect::<Vec<_>>().join("\n")
}

/// The colours of the kind and of the text of an event.
fn colours(ev: &AppEvent) -> (Color, Color) {
    match ev {
        AppEvent::KeyPress { .. } | AppEvent::Typed { .. } => (MUTED, Color::Gray),
        AppEvent::ScreenChange { .. } => (Color::Cyan, Color::White),
        AppEvent::Status { error: true, .. } => (Color::Red, Color::Red),
        AppEvent::Status { .. } => (Color::Green, Color::White),
        AppEvent::Timing { .. } => (Color::Magenta, Color::White),
        AppEvent::Action { .. } => (Color::Yellow, Color::White),
        AppEvent::Trace { level, .. } => {
            let colour = match level {
                TraceLevel::Trace => Color::Cyan,
                TraceLevel::Debug => Color::Blue,
                TraceLevel::Info => Color::White,
                TraceLevel::Warn => Color::Yellow,
                TraceLevel::Error => Color::Red,
            };
            (colour, colour)
        }
    }
}

/// One row, `width` columns wide: time of day, how long it took, kind,
/// text. `words`: those of the filter, marked.
fn event_row(ev: &AppEvent, width: usize, with_screen: bool, words: &[&str]) -> Line<'static> {
    let (kind_colour, text_colour) = colours(ev);
    let mark = |text: &str, style: Style| {
        highlight_spans(text, style, style.fg(Color::Black).bg(Color::Yellow), &match_ranges(text, words))
    };
    let took_colour = match ev.took() {
        Some(took) if took >= SLOW * 10 => Color::Red,
        Some(took) if took >= SLOW => Color::Yellow,
        _ => MUTED,
    };
    let took = ev.took().map(took_text).unwrap_or_default();
    let room = width.saturating_sub(CLOCK_WIDTH + TOOK_WIDTH + 1 + KIND_WIDTH);
    let mut spans = mark(&format!("{} ", ev.at().clock()), Style::default().fg(MUTED));
    spans.extend(mark(&format!("{took:>TOOK_WIDTH$} "), Style::default().fg(took_colour)));
    spans.extend(mark(
        &format!("{:<KIND_WIDTH$}", ev.kind()),
        Style::default().fg(kind_colour).add_modifier(Modifier::BOLD),
    ));
    spans.extend(mark(&truncate(&ev.text(with_screen), room), Style::default().fg(text_colour)));
    Line::from(spans)
}

/// The debug log takes the whole screen: its keys, the events, and a row
/// saying which of how many are shown, or the filter being typed.
pub fn render_debugger(frame: &mut Frame, app: &mut App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // title bar
            Constraint::Min(3),    // event log
            Constraint::Length(1), // status / hint
        ])
        .split(frame.area());

    // ── Title ────────────────────────────────────────────────────────────────
    let ends = if chunks[0].width >= WITH_SCREEN { "  g/G: ends" } else { "" };
    let keys = format!(" DEBUG LOG  /: find  PgUp/PgDn: page{ends}  y: copy  w: save as  c: clear  Esc: close");
    frame.render_widget(
        Paragraph::new(keys)
            .style(Style::default().fg(Color::Magenta).add_modifier(Modifier::BOLD)),
        chunks[0],
    );

    // ── Event list ────────────────────────────────────────────────────────────
    let events = listed(app);
    let total = events.len();
    let list_height = chunks[1].height.saturating_sub(2) as usize; // minus borders

    // `scroll` counts rows back from the newest event: 0 shows the latest.
    // Scrolled back, the rows stay where they are: what came in below since
    // the last frame is added. A scroll beyond the log stops at the oldest.
    let new = app.event_bus.emitted - app.debug_log.drawn;
    let mut scroll = app.event_bus.scroll;
    if scroll > 0 && new > 0 {
        let kept = app.event_bus.events();
        let first_new = kept.get(kept.len().saturating_sub(new));
        let below = first_new.map_or(0, |first| {
            events.iter().rev().take_while(|ev| ev.at().instant >= first.at().instant).count()
        });
        scroll = scroll.saturating_add(below);
    }
    let scroll = scroll.min(total.saturating_sub(list_height));
    let start = total.saturating_sub(list_height + scroll);

    let filter = app.debug_log.filter.clone();
    let words: Vec<&str> = filter.split_whitespace().collect();
    let width = usize::from(chunks[1].width.saturating_sub(2));
    let items: Vec<ListItem<'static>> = (events.iter().skip(start).take(list_height))
        .map(|ev| ListItem::new(event_row(ev, width, chunks[1].width >= WITH_SCREEN, &words)))
        .collect();

    let mut title = format!(" Debug log ({total})");
    if app.trace_min_level != TraceLevel::Trace {
        title.push_str(&format!("  traces {}+", app.trace_min_level.setting_str()));
    }
    if !filter.is_empty() {
        title.push_str(&format!("  matching \"{filter}\""));
    }
    title.push(' ');
    let showing_end = (start + list_height).min(total);
    let mut block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(MUTED));
    // What does not fit: how much above in the upper border, how much below
    // in the lower one, and where this is on a scrollbar between them.
    let more = |sign: char, count: usize, what: &str| {
        let text = format!(" {} {count} {what} ", display_glyph(sign));
        Line::styled(text, Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)).right_aligned()
    };
    if start > 0 {
        block = block.title_top(more('\u{2191}', start, "older"));
    }
    if showing_end < total {
        block = block.title_bottom(more('\u{2193}', total - showing_end, "newer"));
    }
    if total == 0 {
        let text = match filter.is_empty() {
            true => "No events yet. What is done in ghh from now on is listed here.",
            false => "No event matches. Esc clears the filter.",
        };
        frame.render_widget(Paragraph::new(Line::styled(text, Style::default().fg(MUTED))).block(block), chunks[1]);
    } else {
        frame.render_widget(List::new(items).block(block), chunks[1]);
    }
    if total > list_height {
        frame.render_stateful_widget(
            Scrollbar::new(ScrollbarOrientation::VerticalRight),
            chunks[1].inner(Margin::new(0, 1)),
            &mut ScrollbarState::new(total - list_height + 1).position(start),
        );
    }
    // What was drawn: the next `j` counts down from there, and new rows
    // are counted from here on.
    app.event_bus.scroll = scroll;
    app.debug_log.drawn = app.event_bus.emitted;

    // ── Status bar ───────────────────────────────────────────────────────────
    let quiet = Style::default().fg(MUTED);
    let typed = match &app.debug_log.save {
        Some((path, cursor)) => Some(match &app.debug_log.said {
            Some(said) => ("Save as: ", path, *cursor, said.as_str(), Style::default().fg(Color::Red)),
            None if chunks[2].width >= WITH_SCREEN => {
                ("Save as: ", path, *cursor, "Tab: complete the folder  Enter: save  Esc: cancel", quiet)
            }
            None => ("Save as: ", path, *cursor, "Enter: save  Esc: cancel", quiet),
        }),
        None => (app.debug_log.filter_input)
            .then_some(("Filter: ", &filter, app.debug_log.filter_cursor, "Enter: keep  Esc: clear", quiet)),
    };
    if let Some((label, text, cursor, hint, hint_style)) = typed {
        let hint = format!("   {hint}");
        let room = usize::from(chunks[2].width).saturating_sub(label.len() + hint.chars().count());
        let mut spans = vec![Span::styled(label, Style::default().fg(Color::Yellow))];
        spans.extend(cursor_spans(text, cursor, room, Style::default()));
        spans.push(Span::styled(hint, hint_style));
        frame.render_widget(Clear, chunks[2]);
        frame.render_widget(Paragraph::new(Line::from(spans)), chunks[2]);
        return;
    }
    // What a key says has the whole row: there can be a path in it.
    if let Some(said) = &app.debug_log.said {
        return frame.render_widget(Paragraph::new(format!(" {said}")).style(quiet), chunks[2]);
    }
    let status = match total {
        0 => String::new(),
        _ => format!("Showing {}-{showing_end} of {total}", start + 1),
    };
    let rest = super::details::render_repo_name(frame, app, chunks[2], status.is_empty());
    frame.render_widget(Paragraph::new(status).style(quiet), rest);
}

#[cfg(test)]
mod tests {
    use super::event_visible;
    use crate::app::App;
    use crate::app::features::commit_list::testing::{app_with, draw, linear, press, press_all, screen};
    use crate::app::models::Mode;
    use crate::events::{AppEvent, EventTime, ScreenId, TraceLevel};
    use crate::ui::helpers::MUTED;
    use crate::ui::screens::details::named;
    use crossterm::event::KeyCode;
    use ratatui::style::Color;
    use std::time::Duration;

    /// An app with the debug log open over an empty log.
    fn debugger(name: &str) -> App {
        let mut app = app_with(linear(3), name);
        app.event_bus.clear();
        app.nav.push(Mode::Debugger);
        app
    }

    fn trace(app: &mut App, level: TraceLevel, msg: &str) {
        app.event_bus.trace_level(level, msg);
    }

    /// A key press on the commit list that took `ms`.
    fn key(display: &str, does: &str, ms: u64) -> AppEvent {
        AppEvent::KeyPress {
            display: display.into(),
            click: false,
            screen: ScreenId::CommitList,
            does: Some(does.into()),
            took: Some(Duration::from_millis(ms)),
            at: EventTime::now(),
        }
    }

    /// The rows between the two borders, without the time of day and the
    /// blanks of an empty time taken.
    fn log_rows(rows: &[String]) -> Vec<String> {
        rows[2..rows.len() - 2]
            .iter()
            .map(|row| row.trim_matches(['│', ' ', '█', '║', '▲', '▼']).to_string())
            .filter(|row| !row.is_empty())
            .map(|row| row["HH:MM:SS.mmm ".len()..].trim_start().to_string())
            .collect()
    }

    /// min INFO: Info/Warn/Error traces show, Trace/Debug hide. App events
    /// ride the show_events switch, independent of the level.
    #[test]
    fn display_gate_filters_traces_by_level_and_events_by_switch() {
        let trace = |level| AppEvent::Trace { level, msg: "m".into(), at: EventTime::now() };
        let min = TraceLevel::Info;
        assert!(!event_visible(&trace(TraceLevel::Debug), min, true));
        assert!(event_visible(&trace(TraceLevel::Info), min, true));
        assert!(event_visible(&key("j", "", 1), TraceLevel::Error, true), "level never hides events");
        assert!(!event_visible(&key("j", "", 1), TraceLevel::Trace, false), "switch hides events");
        assert!(event_visible(&trace(TraceLevel::Error), min, false), "switch spares traces");
    }

    /// The keys are named on the first row also at 80 columns, `Esc` too.
    #[test]
    fn empty_log_says_so_and_the_title_names_the_keys() {
        let mut app = debugger("dbg-empty");
        let rows = screen(&mut app, 80, 12);
        for hint in ["DEBUG LOG", "/: find", "PgUp/PgDn: page", "y: copy", "w: save as", "c: clear", "Esc: close"] {
            assert!(rows[0].contains(hint), "{hint:?} not in {:?}", rows[0]);
        }
        assert!(rows[1].contains(" Debug log (0)"), "{:?}", rows[1]);
        assert!(rows[2].contains("No events yet."), "{:?}", rows[2]);
        let text = rows.join("\n");
        assert!(!text.contains("subject-0") && !text.contains("Commits"), "the whole screen");
    }

    /// A row: time of day, how long it took, kind, text.
    /// A narrow screen leaves out where a key was pressed, nothing else.
    #[test]
    fn rows_have_kind_text_and_time_taken() {
        let mut app = debugger("dbg-rows");
        app.event_bus.emit(key("b", "branches", 3));
        app.event_bus.emit(AppEvent::Status { text: "No remote.".into(), error: false, at: EventTime::now() });
        app.event_bus.timing("commits of main", Duration::from_millis(1500));
        let rows = screen(&mut app, 120, 12);
        assert!(rows[1].contains(" Debug log (3)"), "{:?}", rows[1]);
        let wide = log_rows(&rows);
        assert_eq!(wide[0], "3.0 ms key     Commit list     b          branches");
        assert_eq!(wide[1], "status  No remote.");
        assert_eq!(wide[2], "1.50 s load    commits of main");
        // The kinds stand under each other, with a time or without.
        let kinds = [(2, " key "), (3, " status "), (4, " load ")].map(|(y, kind)| rows[y].find(kind));
        assert!(kinds[0].is_some() && kinds[0] == kinds[1] && kinds[1] == kinds[2], "{kinds:?}");
        assert!(rows[11].starts_with(&named(&app, "Showing 1-3 of 3")), "{:?}", rows[11]);

        let rows = screen(&mut app, 80, 12);
        assert_eq!(log_rows(&rows)[0], "3.0 ms key     b          branches");
        // A long text is cut, its time stays.
        app.event_bus.timing("x".repeat(200), Duration::from_millis(1));
        let long = screen(&mut app, 80, 12)[5].clone();
        assert!(long.contains("1.0 ms load    xxx") && long.contains("...│"), "{long:?}");
    }

    /// Each kind has its colour, a trace that of its level; a time is
    /// yellow from 100 ms and red from a second on.
    #[test]
    fn rows_are_coloured_by_kind_and_time() {
        let mut app = debugger("dbg-colours");
        app.trace_min_level = TraceLevel::Trace;
        for ms in [5, 100, 1000] {
            app.event_bus.emit(key("j", "down", ms));
        }
        for level in [TraceLevel::Debug, TraceLevel::Info, TraceLevel::Warn, TraceLevel::Error] {
            trace(&mut app, level, "m");
        }
        app.event_bus.emit(AppEvent::Status { text: "Error: no".into(), error: true, at: EventTime::now() });
        let buffer = draw(&mut app, 120, 14);
        let kind = |y: u16| buffer[(23, y)].fg;
        let time = |y: u16| buffer[(21, y)].fg;
        assert_eq!([time(2), time(3), time(4)], [MUTED, Color::Yellow, Color::Red]);
        assert_eq!(kind(2), MUTED);
        assert_eq!([kind(5), kind(6), kind(7), kind(8)], [Color::Blue, Color::White, Color::Yellow, Color::Red]);
        assert_eq!(kind(9), Color::Red);
    }

    /// Settings `debug.log_level` and `debug.log_events`: what they hide is
    /// not drawn and not counted.
    #[test]
    fn settings_hide_traces_and_events() {
        let mut app = debugger("dbg-level");
        trace(&mut app, TraceLevel::Debug, "quiet-detail");
        trace(&mut app, TraceLevel::Warn, "a-warning");
        app.event_bus.emit(key("j", "PRESSED", 1));
        assert!(app.trace_min_level == TraceLevel::Info && app.debug_show_events, "the defaults");
        let rows = screen(&mut app, 120, 12);
        assert_eq!(log_rows(&rows).len(), 2);
        assert!(rows[1].contains(" Debug log (2)  traces INFO+ "), "{:?}", rows[1]);

        app.debug_show_events = false;
        assert_eq!(log_rows(&screen(&mut app, 120, 12)), ["warning a-warning"]);
        app.trace_min_level = TraceLevel::Trace;
        let rows = screen(&mut app, 120, 12);
        assert_eq!(log_rows(&rows).len(), 2);
        assert!(!rows[1].contains("traces"), "everything: no level in the title");
    }

    /// More events than rows: the newest are shown; scrolling back shows
    /// older ones, and stops at the oldest however far it is scrolled.
    #[test]
    fn scrolled_log_shows_older_events_and_stops_at_the_oldest() {
        let mut app = debugger("dbg-scroll");
        let add = |app: &mut App, i: usize| trace(app, TraceLevel::Info, &format!("event-{i:02}"));
        (0..20).for_each(|i| add(&mut app, i));
        // 12 rows: title, border, 8 log rows, border, status.
        let ends = |app: &mut App| {
            let log = log_rows(&screen(app, 120, 12));
            [&log[0], &log[7]].map(|row| row[row.len() - 2..].parse::<usize>().unwrap())
        };
        assert_eq!(ends(&mut app), [12, 19]);
        app.event_bus.scroll = 5;
        assert_eq!(ends(&mut app), [7, 14]);
        // What comes in below does not move the rows being read.
        add(&mut app, 20);
        trace(&mut app, TraceLevel::Debug, "not shown: no row");
        add(&mut app, 21);
        assert_eq!(ends(&mut app), [7, 14]);
        assert_eq!(ends(&mut app), [7, 14], "nor do they later");
        press(&mut app, KeyCode::Char('g'));
        assert_eq!(ends(&mut app), [0, 7]);
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(ends(&mut app), [1, 8], "j after g shows one newer row");
        press(&mut app, KeyCode::Char('G'));
        assert_eq!(ends(&mut app), [14, 21]);
    }

    /// What does not fit is counted in the borders, above and below, and a
    /// scrollbar shows where the rows are; none of it when all fit.
    #[test]
    fn borders_say_how_many_events_are_above_and_below() {
        let mut app = debugger("dbg-more");
        (0..8).for_each(|i| trace(&mut app, TraceLevel::Info, &format!("event-{i}")));
        let signs = |app: &mut App| {
            let rows = screen(app, 80, 12);
            let bar: String = rows[2..10].iter().filter_map(|row| row.chars().last()).collect();
            (rows[1].contains("older"), rows[10].contains("newer"), bar)
        };
        assert_eq!(signs(&mut app), (false, false, "│".repeat(8)));
        (8..20).for_each(|i| trace(&mut app, TraceLevel::Info, &format!("event-{i}")));
        let rows = screen(&mut app, 80, 12);
        assert!(rows[1].ends_with(" ↑ 12 older ┐") && !rows[10].contains("newer"), "{rows:?}");
        let at_end = signs(&mut app).2;
        assert!(at_end.starts_with('▲') && at_end.ends_with("█▼"), "{at_end}");
        press(&mut app, KeyCode::Up);
        let rows = screen(&mut app, 80, 12);
        assert!(rows[1].ends_with(" ↑ 11 older ┐") && rows[10].ends_with(" ↓ 1 newer ┘"), "{rows:?}");
        press(&mut app, KeyCode::Char('g'));
        let (older, newer, bar) = signs(&mut app);
        assert!(!older && newer && bar.starts_with("▲█"), "{bar}");
    }

    /// `/` keeps the rows with all words, of the kind and the text alike;
    /// `slow` finds what took long. Enter keeps the filter, Esc takes it
    /// off first and closes the log after.
    #[test]
    fn filter_shows_only_the_rows_with_all_its_words() {
        let mut app = debugger("dbg-filter");
        app.event_bus.emit(key("b", "branches", 3));
        app.event_bus.emit(key("r", "reload", 300));
        app.event_bus.timing("commits of main", Duration::from_millis(40));
        trace(&mut app, TraceLevel::Info, "branches read");
        let typed = |app: &mut App, text: &str| {
            press(app, KeyCode::Char('/'));
            press_all(app, &text.chars().map(KeyCode::Char).collect::<Vec<_>>());
        };
        typed(&mut app, "KEY bran");
        let rows = screen(&mut app, 80, 12);
        assert_eq!(log_rows(&rows).len(), 1);
        assert!(rows[1].contains("Debug log (1)  traces INFO+  matching \"KEY bran\""), "{:?}", rows[1]);
        assert!(rows[11].starts_with("Filter: KEY bran") && rows[11].contains("Enter: keep  Esc: clear"));
        let buffer = draw(&mut app, 80, 12);
        assert_eq!(buffer[(23, 2)].bg, Color::Yellow, "the match is marked");
        // Letters are text: q does not quit, c does not clear.
        assert!(!press(&mut app, KeyCode::Char('q')));
        assert!(screen(&mut app, 80, 12)[2].contains("No event matches."));
        press_all(&mut app, &[KeyCode::Backspace, KeyCode::Enter]);
        assert_eq!(super::log_text(&app).lines().count(), 1, "y copies what is listed");
        press(&mut app, KeyCode::Esc);
        assert!(app.debug_log.filter.is_empty() && matches!(app.mode(), Mode::Debugger));
        typed(&mut app, "slow");
        assert!(log_rows(&screen(&mut app, 80, 12))[0].contains("reload"));
        press_all(&mut app, &[KeyCode::Esc, KeyCode::Esc]);
        assert!(matches!(app.mode(), Mode::Normal));
    }
}

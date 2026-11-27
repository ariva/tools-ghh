//! The event bus: every key press, screen change, action and trace line goes
//! through it. It keeps the last ones in memory for the debugger screen and
//! copies each to the log file through `tracing`.

use crate::events::models::{AppEvent, EventTime, TraceLevel};
use std::collections::VecDeque;
use std::time::Instant;

/// Side-effect handler — implement this to write events to a file, network, etc.
#[allow(dead_code)]
pub trait EventHandler {
    fn handle(&mut self, event: &AppEvent);
}

/// Central event bus: dispatches to handlers and keeps an in-memory ring-buffer log.
pub struct EventBus {
    /// The newest `capacity` events, oldest first.
    log: VecDeque<AppEvent>,
    /// How many events are kept; one more pushes the oldest out.
    capacity: usize,
    handlers: Vec<Box<dyn EventHandler>>,
    /// When the bus was made: the zero of `elapsed_ms`.
    #[allow(dead_code)]
    started_at: Instant,
    /// Rows the debugger screen is scrolled back from the newest event
    /// (0: the newest is at the bottom). May be larger than the log; the
    /// renderer stops at the oldest row.
    pub scroll: usize,
}

impl EventBus {
    /// An empty bus that keeps the newest `capacity` events.
    pub fn new(capacity: usize) -> Self {
        Self {
            log: VecDeque::with_capacity(capacity),
            capacity,
            handlers: Vec::new(),
            started_at: Instant::now(),
            scroll: 0,
        }
    }

    /// Register a side-effect handler (file logger, etc.).
    #[allow(dead_code)]
    pub fn add_handler(&mut self, handler: Box<dyn EventHandler>) {
        self.handlers.push(handler);
    }

    /// Emit an event: log to tracing (→ log file), fan out to handlers, append to ring buffer.
    ///
    /// Uses `target: "events::bus"` for tracing calls so that `EventBusLayer`
    /// can filter them out and break the recursion cycle.
    pub fn emit(&mut self, event: AppEvent) {
        // Log every event via tracing so it appears in the log file with a
        // consistent format alongside other tracing output.
        match &event {
            AppEvent::KeyPress {
                display: key_str,
                screen,
                ..
            } => tracing::debug!(target: "events::bus",
                    screen = screen.as_str(), key = key_str.as_str(), "event: key-press"),
            AppEvent::ScreenChange { from, to, .. } => tracing::info!(target: "events::bus",
                    from = from.as_str(), to = to.as_str(), "event: screen-change"),
            AppEvent::Action { kind, screen, .. } => tracing::info!(target: "events::bus",
                    screen = screen.as_str(), action = %kind.as_str(), "event: action"),
            AppEvent::Trace { level, msg, .. } => tracing::debug!(target: "events::bus",
                    level = level.as_str(), message = msg.as_str(), "event: trace"),
        }

        for h in &mut self.handlers {
            h.handle(&event);
        }
        // Full: the oldest event goes. A view scrolled back is counted from
        // the newest row, so one step less keeps the same rows on screen.
        if self.log.len() == self.capacity {
            self.log.pop_front();
            self.scroll = self.scroll.saturating_sub(1);
        }
        self.log.push_back(event);
    }

    /// Convenience: emit a Trace event at Debug level.
    #[allow(dead_code)]
    pub fn trace(&mut self, msg: impl Into<String>) {
        self.emit(AppEvent::Trace {
            level: TraceLevel::Debug,
            msg: msg.into(),
            at: EventTime::now(),
        });
    }

    /// Emit a Trace event at the given level.
    #[allow(dead_code)]
    pub fn trace_level(&mut self, level: TraceLevel, msg: impl Into<String>) {
        self.emit(AppEvent::Trace {
            level,
            msg: msg.into(),
            at: EventTime::now(),
        });
    }

    /// The events kept in memory, oldest first.
    pub fn events(&self) -> &VecDeque<AppEvent> {
        &self.log
    }

    /// Milliseconds from the creation of the bus to the event time `at`.
    #[allow(dead_code)]
    pub fn elapsed_ms(&self, at: &EventTime) -> u64 {
        at.instant.duration_since(self.started_at).as_millis() as u64
    }

    /// Forget every kept event (`c` in the debugger). The log file is not
    /// touched.
    pub fn clear(&mut self) {
        self.log.clear();
        self.scroll = 0;
    }

    // ── scroll helpers ────────────────────────────────────────────────────
    // `scroll` = rows back from the bottom of the log.
    // 0  → newest events visible at the bottom.
    // N  → N rows scrolled back toward older events.
    // Renderer computes: start = total.saturating_sub(list_height + scroll)

    pub fn scroll_down(&mut self) {
        // Move toward newer events.
        self.scroll = self.scroll.saturating_sub(1);
    }

    pub fn scroll_up(&mut self) {
        // Move toward older events (no hard cap — renderer clamps via saturating_sub).
        self.scroll = self.scroll.saturating_add(1);
    }

    /// A page of `rows` toward older (`up`) or newer events; the renderer
    /// stops the scroll at the oldest one.
    pub fn scroll_page(&mut self, rows: usize, up: bool) {
        self.scroll = if up {
            self.scroll.saturating_add(rows)
        } else {
            self.scroll.saturating_sub(rows)
        };
    }

    pub fn scroll_to_start(&mut self) {
        // Jump to oldest events (top). A large sentinel: the next frame
        // brings it back to the oldest row.
        self.scroll = usize::MAX / 2;
    }

    /// Jump to the newest events (bottom).
    pub fn jump_to_end(&mut self) {
        self.scroll = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::{EventBus, EventHandler};
    use crate::events::models::{AppEvent, TraceLevel};
    use std::cell::RefCell;
    use std::rc::Rc;

    /// The description of every kept event, oldest first.
    fn messages(bus: &EventBus) -> Vec<String> {
        bus.events().iter().map(AppEvent::description).collect()
    }

    #[test]
    fn emitted_events_are_kept_in_order() {
        let mut bus = EventBus::new(10);
        bus.trace("one");
        bus.trace_level(TraceLevel::Error, "two");
        assert_eq!(messages(&bus), vec!["[DBG] one", "[ERR] two"]);
    }

    /// The log is a ring: at capacity the oldest event goes, and a scrolled
    /// view moves with it so it keeps showing the same rows.
    #[test]
    fn full_log_drops_the_oldest_event_and_keeps_the_scrolled_rows() {
        let mut bus = EventBus::new(3);
        for i in 0..3 {
            bus.trace(format!("m{i}"));
        }
        bus.scroll = 2;
        bus.trace("m3");
        assert_eq!(messages(&bus), vec!["[DBG] m1", "[DBG] m2", "[DBG] m3"]);
        assert_eq!(bus.scroll, 1, "one row went away under the view");
        bus.scroll = 0;
        bus.trace("m4");
        assert_eq!(bus.events().len(), 3);
        assert_eq!(bus.scroll, 0, "at the newest row: stays there");
    }

    /// Every scroll helper: down stops at 0, up and page-up never overflow,
    /// "to start" is a number far past any log.
    #[test]
    fn scroll_is_rows_back_from_the_newest_event() {
        let mut bus = EventBus::new(10);
        assert_eq!(bus.scroll, 0);
        bus.scroll_down();
        assert_eq!(bus.scroll, 0, "already at the newest");
        bus.scroll_up();
        bus.scroll_up();
        assert_eq!(bus.scroll, 2);
        bus.scroll_down();
        assert_eq!(bus.scroll, 1);
        bus.scroll_page(7, true);
        assert_eq!(bus.scroll, 8);
        bus.scroll_page(5, false);
        assert_eq!(bus.scroll, 3);
        bus.scroll_page(5, false);
        assert_eq!(bus.scroll, 0, "a page down stops at the newest");
        bus.scroll_to_start();
        assert!(bus.scroll > 1_000_000, "far back: the renderer stops it");
        bus.scroll_up();
        bus.scroll_page(usize::MAX, true);
        assert_eq!(bus.scroll, usize::MAX, "no overflow");
        bus.jump_to_end();
        assert_eq!(bus.scroll, 0);
    }

    #[test]
    fn clear_empties_the_log_and_resets_the_scroll() {
        let mut bus = EventBus::new(10);
        bus.trace("one");
        bus.scroll_up();
        bus.clear();
        assert!(bus.events().is_empty());
        assert_eq!(bus.scroll, 0);
        bus.trace("two");
        assert_eq!(messages(&bus), vec!["[DBG] two"], "usable after a clear");
    }

    /// A handler sees every event, also the ones the ring has dropped since.
    #[test]
    fn handlers_get_every_event() {
        struct Recorder(Rc<RefCell<Vec<String>>>);
        impl EventHandler for Recorder {
            fn handle(&mut self, event: &AppEvent) {
                self.0.borrow_mut().push(event.description());
            }
        }
        let seen = Rc::new(RefCell::new(Vec::new()));
        let mut bus = EventBus::new(1);
        bus.add_handler(Box::new(Recorder(seen.clone())));
        bus.trace("one");
        bus.trace("two");
        assert_eq!(*seen.borrow(), vec!["[DBG] one", "[DBG] two"]);
        assert_eq!(bus.events().len(), 1);
    }

    #[test]
    fn elapsed_is_counted_from_the_start_of_the_bus() {
        let bus = EventBus::new(1);
        let at = crate::events::models::EventTime::now();
        assert!(bus.elapsed_ms(&at) < 60_000);
    }
}

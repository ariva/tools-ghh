//! The event bus: every key press, screen change, action and trace line goes
//! through it. It keeps the last ones in memory for the debugger screen and
//! copies each to the log file through `tracing`.

use crate::events::models::{AppEvent, EventTime, ScreenId, TraceLevel, took_text, without_passwords};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// From here on a time counts as slow: it is coloured in the debug log, and
/// the log file gets it.
pub const SLOW: Duration = Duration::from_millis(100);

/// What threads have read since `forget_timed`, and how long each took.
static TIMED: Mutex<Vec<(String, Duration)>> = Mutex::new(Vec::new());

/// Do `work` on this thread and keep how long it took under the name
/// `what`. The main loop sees only every 50 ms that something has come, which
/// is long beside a short reading.
pub fn timed<T>(what: String, work: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let result = work();
    note_timed(what, started.elapsed());
    result
}

/// `what` was read in `took`, measured elsewhere.
pub fn note_timed(what: String, took: Duration) {
    if let Ok(mut done) = TIMED.lock() {
        done.push((what, took));
    }
}

/// How long the reading `what` took, all its parts together, when its
/// thread measured it.
pub fn take_timed(what: &str) -> Option<Duration> {
    let mut done = TIMED.lock().ok()?;
    let parts = done.extract_if(.., |(name, _)| name == what);
    parts.map(|(_, took)| took).reduce(|all, took| all + took)
}

/// Drop what nobody asked about: readings that were no longer wanted.
pub fn forget_timed() {
    if let Ok(mut done) = TIMED.lock() {
        done.clear();
    }
}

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
    /// Events emitted since the start, the dropped ones too. The debug log
    /// sees by it how many rows came in below a view that is scrolled back.
    pub emitted: usize,
    /// When the key or click came that went to a screen no frame was drawn
    /// of yet.
    undrawn: Option<Instant>,
}

impl EventBus {
    /// An empty bus that keeps the newest `capacity` events.
    pub fn new(capacity: usize) -> Self {
        Self {
            log: VecDeque::new(),
            capacity,
            handlers: Vec::new(),
            started_at: Instant::now(),
            scroll: 0,
            emitted: 0,
            undrawn: None,
        }
    }

    /// How many events are kept.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Keep the newest `capacity` events from now on.
    pub fn set_capacity(&mut self, capacity: usize) {
        self.capacity = capacity;
        self.log.drain(..self.log.len().saturating_sub(capacity));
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
    pub fn emit(&mut self, mut event: AppEvent) {
        if let AppEvent::Status { text, .. } | AppEvent::Trace { msg: text, .. } = &mut event
            && text.contains("://")
        {
            *text = without_passwords(text);
        }
        // A run of typed keys is written once it is over.
        if let Some(typed @ AppEvent::Typed { .. }) = self.log.back() {
            Self::write_to_file(typed);
        }
        if !matches!(event, AppEvent::Typed { .. }) {
            Self::write_to_file(&event);
        }
        for h in &mut self.handlers {
            h.handle(&event);
        }
        // Full: the oldest event goes.
        if self.log.len() >= self.capacity {
            self.log.pop_front();
        }
        self.log.push_back(event);
        self.emitted += 1;
    }

    /// One line of the log file: every event in the same form.
    fn write_to_file(event: &AppEvent) {
        let took = event.took().map(|took| format!("  ({})", took_text(took))).unwrap_or_default();
        let line = format!("{}: {}{took}", event.kind(), event.text(true));
        match event {
            AppEvent::KeyPress { .. } | AppEvent::Typed { .. } | AppEvent::Trace { .. } => {
                tracing::debug!(target: "events::bus", "{line}");
            }
            _ => tracing::info!(target: "events::bus", "{line}"),
        }
    }

    /// The key or click logged last was handled: what it did, when that is
    /// known better than before, and how long it took.
    pub fn finish_key(&mut self, done: Option<String>, spent: Duration) {
        let key = self.log.iter_mut().rev().find(|event| matches!(event, AppEvent::KeyPress { .. }));
        let Some(event) = key else {
            return;
        };
        if let AppEvent::KeyPress { does, took, .. } = event
            && took.is_none()
        {
            *took = Some(spent);
            if done.is_some() {
                *does = done;
            }
            // The file has its line from before it was handled, in case
            // that never ended.
            if spent >= SLOW {
                Self::write_to_file(event);
            }
        }
    }

    /// `count` keys were typed into a text field of `screen`; one event for
    /// all typed in a row.
    pub fn typed(&mut self, count: usize, screen: ScreenId) {
        if let Some(AppEvent::Typed { count: before, screen: on, .. }) = self.log.back_mut()
            && *on == screen
        {
            *before += count;
        } else if count > 0 {
            self.emit(AppEvent::Typed { count, screen, at: EventTime::now() });
        }
    }

    /// The app went to another screen, by a key or click that came at `since`.
    pub fn screen_changed(&mut self, from: ScreenId, to: ScreenId, since: Instant) {
        self.emit(AppEvent::ScreenChange { from, to, drawn: None, at: EventTime::now() });
        self.undrawn = Some(since);
    }

    /// A frame of `screen` was drawn in `took`. The first one after a
    /// switch tells how long the switch took; any other is an event only
    /// when it was slow.
    pub fn frame_drawn(&mut self, screen: &ScreenId, took: Duration) {
        if let Some(since) = self.undrawn.take() {
            let change = self.log.iter_mut().rev().find_map(|event| match event {
                AppEvent::ScreenChange { drawn, .. } => Some(drawn),
                _ => None,
            });
            if let Some(drawn) = change {
                *drawn = Some(since.elapsed());
            }
        } else if took >= SLOW {
            self.timing(format!("drawing {screen}"), took);
        }
    }

    /// Something was read or computed in `took`.
    pub fn timing(&mut self, what: impl Into<String>, took: Duration) {
        self.emit(AppEvent::Timing { what: what.into(), took, at: EventTime::now() });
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
    use crate::events::models::{AppEvent, EventTime, ScreenId, TraceLevel};
    use std::time::{Duration, Instant};
    use std::cell::RefCell;
    use std::rc::Rc;

    /// The description of every kept event, oldest first.
    fn messages(bus: &EventBus) -> Vec<String> {
        bus.events().iter().map(|event| format!("{} {}", event.kind(), event.text(false))).collect()
    }

    #[test]
    fn emitted_events_are_kept_in_order() {
        let mut bus = EventBus::new(10);
        bus.trace("one");
        bus.trace_level(TraceLevel::Error, "two");
        assert_eq!(messages(&bus), vec!["debug one", "error two"]);
    }

    /// The log is a ring: at capacity the oldest event goes.
    #[test]
    fn full_log_drops_the_oldest_event() {
        let mut bus = EventBus::new(3);
        for i in 0..4 {
            bus.trace(format!("m{i}"));
        }
        assert_eq!(messages(&bus), vec!["debug m1", "debug m2", "debug m3"]);
        assert_eq!(bus.emitted, 4, "the dropped one counts");
        // Setting `debug.max_events`, changed while running.
        bus.set_capacity(2);
        assert_eq!(messages(&bus), vec!["debug m2", "debug m3"]);
        bus.trace("m4");
        assert_eq!(messages(&bus), vec!["debug m3", "debug m4"]);
    }

    /// Keys typed in a row are one event with their number; another event
    /// or another screen begins a new one.
    #[test]
    fn typed_keys_are_counted_in_one_event() {
        let mut bus = EventBus::new(10);
        bus.typed(0, ScreenId::Staging);
        for _ in 0..3 {
            bus.typed(1, ScreenId::Staging);
        }
        bus.trace("between");
        bus.typed(1, ScreenId::Staging);
        bus.typed(5, ScreenId::Tags);
        assert_eq!(
            messages(&bus),
            ["typed 3 keys typed", "debug between", "typed 1 key typed", "typed 5 keys typed"]
        );
    }

    /// The time of a key goes to the key, also when what it did was logged
    /// after it; the time of a switch is that of its first frame.
    #[test]
    fn times_are_added_to_the_event_they_belong_to() {
        let mut bus = EventBus::new(10);
        let key = |display: &str| AppEvent::KeyPress {
            display: display.into(),
            click: false,
            screen: ScreenId::CommitList,
            does: None,
            took: None,
            at: EventTime::now(),
        };
        let ms = Duration::from_millis;
        bus.finish_key(None, ms(1)); // Nothing logged: nothing happens.
        bus.emit(key("b"));
        bus.screen_changed(ScreenId::CommitList, ScreenId::Refs, Instant::now());
        bus.finish_key(Some("branches".into()), ms(3));
        bus.finish_key(None, ms(99));
        assert_eq!(bus.events()[0].took(), Some(ms(3)), "only once");
        assert_eq!(bus.events()[0].text(false), "b          branches");
        assert_eq!(bus.events()[1].took(), None, "no frame yet");
        bus.frame_drawn(&ScreenId::Refs, ms(5));
        assert!(bus.events()[1].took().is_some());
        bus.frame_drawn(&ScreenId::Refs, ms(5));
        assert_eq!(bus.events().len(), 2, "a frame like any other");
        bus.frame_drawn(&ScreenId::Refs, ms(250));
        assert_eq!(messages(&bus)[2], "load drawing Branches");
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
        assert_eq!(messages(&bus), vec!["debug two"], "usable after a clear");
    }

    /// A handler sees every event, also the ones the ring has dropped since.
    #[test]
    fn handlers_get_every_event() {
        struct Recorder(Rc<RefCell<Vec<String>>>);
        impl EventHandler for Recorder {
            fn handle(&mut self, event: &AppEvent) {
                self.0.borrow_mut().push(format!("{} {}", event.kind(), event.text(false)));
            }
        }
        let seen = Rc::new(RefCell::new(Vec::new()));
        let mut bus = EventBus::new(1);
        bus.add_handler(Box::new(Recorder(seen.clone())));
        bus.trace("one");
        bus.trace("two");
        assert_eq!(*seen.borrow(), vec!["debug one", "debug two"]);
        assert_eq!(bus.events().len(), 1);
    }

    #[test]
    fn elapsed_is_counted_from_the_start_of_the_bus() {
        let bus = EventBus::new(1);
        let at = crate::events::models::EventTime::now();
        assert!(bus.elapsed_ms(&at) < 60_000);
    }
}

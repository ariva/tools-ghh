//! Logging setup: one `tracing` subscriber that feeds the debugger screen
//! (through a channel to the event bus) and, when asked, a log file.

use std::sync::mpsc;
use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::Layer;
use tracing_subscriber::layer::Context;

// ── Forwarded event ───────────────────────────────────────────────────────────

/// A tracing event forwarded to the EventBus for display in the debugger screen.
pub struct ForwardedTrace {
    pub level: String,  // "TRACE" | "DEBUG" | "INFO" | "WARN" | "ERROR"
    pub target: String, // module path, e.g. "ghh::app::features::edit"
    pub message: String,
}

// ── Custom Layer ──────────────────────────────────────────────────────────────

/// Tracing `Layer` that forwards events to the EventBus via an mpsc channel.
pub struct EventBusLayer {
    tx: mpsc::SyncSender<ForwardedTrace>,
}

impl EventBusLayer {
    /// `tx` is the sending end of the channel `setup_tracing` returns the
    /// receiver of.
    pub fn new(tx: mpsc::SyncSender<ForwardedTrace>) -> Self {
        Self { tx }
    }
}

/// Picks the `message` field out of a tracing event; other fields are
/// dropped.
struct MsgVisitor {
    message: String,
}

impl Visit for MsgVisitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message = value.to_owned();
        }
    }
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            // `fmt::Arguments` implements Debug via Display, so no extra quotes.
            self.message = format!("{value:?}");
        }
    }
}

impl<S: Subscriber> Layer<S> for EventBusLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let meta = event.metadata();
        // Skip events emitted by EventBus itself (target "events::bus") to
        // prevent the recursion cycle: emit() → tracing → EventBusLayer → emit().
        if meta.target() == "events::bus" {
            return;
        }
        let mut v = MsgVisitor {
            message: String::new(),
        };
        event.record(&mut v);
        // try_send: when the channel is full the line is dropped. Logging
        // must never block the thread that logs.
        let _ = self.tx.try_send(ForwardedTrace {
            level: meta.level().to_string(),
            target: meta.target().to_string(),
            message: v.message,
        });
    }
}

// ── Subscriber setup ──────────────────────────────────────────────────────────

/// What the log file gets: a minimum level for app traces plus an
/// independent switch for app events (target "events::bus").
pub struct FileLogConfig {
    /// App traces at this level or more severe are written.
    pub level: tracing_subscriber::filter::LevelFilter,
    /// Whether app events (key presses, screen changes, actions) are
    /// written, whatever `level` is.
    pub log_events: bool,
}

/// The file layer's per-event decision — pure so tests can pin it.
/// Event lines (target "events::bus") ride the `log_events` switch alone;
/// everything else passes the level gate.
pub(crate) fn file_log_allows(
    target: &str,
    level: &tracing::Level,
    config_level: tracing_subscriber::filter::LevelFilter,
    log_events: bool,
) -> bool {
    if target == "events::bus" {
        return log_events;
    }
    config_level >= *level
}

/// Starts tracing for the whole program. With a `log_path`, events also
/// go to that file (`tail -f` it from a second terminal).
///
/// Keep the returned guard alive until exit, or the file writer stops; it
/// is `None` without a log file. The receiver carries the events for the
/// debugger screen: drain it every turn of the event loop.
///
/// What is captured: what `RUST_LOG` allows when it is set, else
/// everything. The debugger and the file apply their own levels after.
pub fn setup_tracing(
    log_path: Option<&str>,
    file_config: FileLogConfig,
) -> (
    Option<WorkerGuard>,
    std::sync::mpsc::Receiver<ForwardedTrace>,
) {
    use tracing_subscriber::{
        EnvFilter, filter::filter_fn, layer::SubscriberExt, util::SubscriberInitExt,
    };

    // Bounded: lines logged faster than the event loop drains them are
    // dropped by the layer, not queued without end.
    let (tx, rx) = std::sync::mpsc::sync_channel::<ForwardedTrace>(1000);

    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("trace"));

    let registry = tracing_subscriber::registry()
        .with(filter)
        .with(EventBusLayer::new(tx));

    if let Some(path) = log_path {
        // A bare file name has an empty parent: it goes to the current folder.
        let path = std::path::Path::new(path);
        let dir = match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => std::path::Path::new("."),
        };
        let _ = std::fs::create_dir_all(dir);
        // Each start begins a fresh log file (matters for static names like
        // the default logs.txt; dated patterns rotate by name anyway).
        let _ = std::fs::write(path, "");
        let file_name = path
            .file_name()
            .map(|name| name.to_owned())
            .unwrap_or_else(|| "logs.txt".into());
        // `never`: one file for the whole run, no rotation by the appender.
        let file_appender = tracing_appender::rolling::never(dir, file_name);
        let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);
        let FileLogConfig { level, log_events } = file_config;
        registry
            .with(
                tracing_subscriber::fmt::layer()
                    .with_writer(non_blocking)
                    .with_ansi(false)
                    .with_target(true)
                    .with_level(true)
                    .with_filter(filter_fn(move |meta| {
                        file_log_allows(meta.target(), meta.level(), level, log_events)
                    })),
            )
            .init();
        (Some(guard), rx)
    } else {
        registry.init();
        (None, rx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracing_subscriber::{EnvFilter, layer::SubscriberExt};

    /// The whole capture side of the pipeline: every tracing level passes an
    /// all-permissive filter and arrives on the channel with the level string
    /// `drain_tracing_events` expects. Uses a scoped subscriber, not the
    /// global one, so tests stay independent.
    #[test]
    fn all_five_levels_forward_through_the_layer() {
        let (tx, rx) = std::sync::mpsc::sync_channel::<ForwardedTrace>(100);
        // Uppercase directive: RUST_LOG=TRACE must work like trace.
        let subscriber = tracing_subscriber::registry()
            .with(EnvFilter::new("TRACE"))
            .with(EventBusLayer::new(tx));
        tracing::subscriber::with_default(subscriber, || {
            tracing::error!("e");
            tracing::warn!("w");
            tracing::info!("i");
            tracing::debug!("d");
            tracing::trace!("t");
        });
        let got: Vec<(String, String)> = rx.try_iter().map(|t| (t.level, t.message)).collect();
        assert_eq!(
            got,
            vec![
                ("ERROR".into(), "e".into()),
                ("WARN".into(), "w".into()),
                ("INFO".into(), "i".into()),
                ("DEBUG".into(), "d".into()),
                ("TRACE".into(), "t".into()),
            ]
        );
    }

    /// A capture filter of "info" (as RUST_LOG=info sets it) drops debug and
    /// trace before any layer sees them: the debugger cannot show them then.
    /// Without RUST_LOG everything is captured.
    #[test]
    fn default_info_filter_drops_debug_and_trace() {
        let (tx, rx) = std::sync::mpsc::sync_channel::<ForwardedTrace>(100);
        let subscriber = tracing_subscriber::registry()
            .with(EnvFilter::new("info"))
            .with(EventBusLayer::new(tx));
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!("i");
            tracing::debug!("d");
            tracing::trace!("t");
        });
        let levels: Vec<String> = rx.try_iter().map(|t| t.level).collect();
        assert_eq!(levels, vec!["INFO".to_string()]);
    }

    /// File gate: events ride the log_events switch regardless of level;
    /// app traces pass the configured level only.
    #[test]
    fn file_gate_splits_events_from_levels() {
        use super::file_log_allows;
        use tracing::Level;
        use tracing_subscriber::filter::LevelFilter;
        // Events: only the switch matters (bus logs them at DEBUG).
        assert!(file_log_allows(
            "events::bus",
            &Level::DEBUG,
            LevelFilter::ERROR,
            true
        ));
        assert!(!file_log_allows(
            "events::bus",
            &Level::ERROR,
            LevelFilter::TRACE,
            false
        ));
        // App traces: level gate, independent of the events switch.
        assert!(file_log_allows(
            "app",
            &Level::INFO,
            LevelFilter::INFO,
            false
        ));
        assert!(!file_log_allows(
            "app",
            &Level::DEBUG,
            LevelFilter::INFO,
            true
        ));
        assert!(file_log_allows(
            "app",
            &Level::TRACE,
            LevelFilter::TRACE,
            false
        ));
    }

    /// events::bus target must be skipped — it is the recursion guard.
    #[test]
    fn event_bus_target_is_not_forwarded() {
        let (tx, rx) = std::sync::mpsc::sync_channel::<ForwardedTrace>(100);
        let subscriber = tracing_subscriber::registry()
            .with(EnvFilter::new("trace"))
            .with(EventBusLayer::new(tx));
        tracing::subscriber::with_default(subscriber, || {
            tracing::debug!(target: "events::bus", "loop");
            tracing::debug!("kept");
        });
        let messages: Vec<String> = rx.try_iter().map(|t| t.message).collect();
        assert_eq!(messages, vec!["kept".to_string()]);
    }
}

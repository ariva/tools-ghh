//! App events: the bus that collects them (`bus`) and what they are
//! (`models`). The debug log and the log file show them.

pub mod bus;
pub mod models;
pub mod stream;

#[allow(unused_imports)]
pub use bus::{EventBus, EventHandler, SLOW, forget_timed, note_timed, take_timed, timed};
#[allow(unused_imports)]
pub use models::{ActionKind, AppEvent, EventTime, ScreenId, TraceLevel, format_key_event, took_text, without_passwords};

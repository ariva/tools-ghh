//! App events: the bus that collects them (`bus`) and what they are
//! (`models`). The debugger screen and the log file show them.

pub mod bus;
pub mod models;

#[allow(unused_imports)]
pub use bus::{EventBus, EventHandler};
#[allow(unused_imports)]
pub use models::{ActionKind, AppEvent, EventTime, ScreenId, TraceLevel, format_key_event};

//! `--auto`: replay a script of key presses instead of waiting for the
//! keyboard. Used by the tests, the benchmarks and the demo recordings.

mod commands;
pub mod keys;
mod loader;

pub use commands::AutomationCommand;
pub use loader::{Error, load_automation_commands};

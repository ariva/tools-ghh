//! Text input: the vim-like multi-line editor of the message popups
//! (`widget`, `keys`), the one-line input (`line`) and the history of
//! what was typed (`history`).

pub mod keys;
pub mod history;
pub mod line;
pub mod widget;

pub use keys::{EditorKeyOutcome, handle_editor_key};
pub use widget::MultilineEditor;

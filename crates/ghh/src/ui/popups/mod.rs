//! Popups: what is drawn over a screen. One file per popup.

mod about;
mod choice;
mod confirm;
mod context_menu;
mod edit;
mod help;
pub(crate) mod search;
mod shell;
mod squash_msg;
mod switched;

pub use about::render_about_popup;
pub use choice::render_choice_popup;
pub use confirm::render_confirm_popup;
pub use context_menu::render_context_menu;
pub use edit::render_edit_popup;
pub use help::render_help_popup;
pub use search::render_search_popup;
pub use shell::render_shell_popup;
pub use squash_msg::render_multiline_editor_popup;
pub use switched::render_switched_popup;

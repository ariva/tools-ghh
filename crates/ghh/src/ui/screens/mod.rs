//! The full-screen views, one file per view. Each draws from `App` and
//! takes its geometry from `app::layout`, so the mouse tests the same rects.

pub(crate) mod commit_list;
mod debugger;
pub mod details;
pub(crate) mod diff;
mod files_column;
mod options;
mod refs;
mod reflog;
mod repos;
mod staging;
mod stash;
mod undo;

pub use commit_list::render_normal;
pub use debugger::render_debugger;
pub use options::render_options;
pub use refs::render_refs;
pub use reflog::render_reflog;
pub use repos::render_repos;
pub use staging::render_staging;
pub use stash::render_stash;
pub use undo::render_undo;

//! The full-screen views, one file per view. Each draws from `App` and
//! takes its geometry from `app::layout`, so the mouse tests the same rects.

pub(crate) mod commit_list;
mod compare;
mod conflict;
pub(crate) mod debugger;
pub mod details;
pub(crate) mod diff;
pub(crate) mod diff_words;
mod files_column;
pub(crate) mod options;
mod refs;
mod reflog;
mod repos;
pub(crate) mod staging;
mod stash;
mod undo;

pub use commit_list::render_normal;
pub use compare::render_compare;
pub use conflict::render_conflict;
pub use debugger::render_debugger;
pub use options::render_options;
pub use refs::render_refs;
pub use reflog::render_reflog;
pub use repos::render_repos;
pub use staging::render_staging;
pub use stash::render_stash;
pub use undo::render_undo;

/// The text of the Details pane of the view on screen, a line of the
/// pane a line: what "Copy details" of a menu copies. `None`: the view
/// has no such pane, or nothing is selected in it.
pub(crate) fn details_text(app: &crate::app::App) -> Option<String> {
    use crate::app::Mode;
    let lines = match app.mode() {
        Mode::Stash => stash::details_lines(app.stash.as_ref().filter(|stash| stash.selected().is_some())?),
        Mode::UndoList => undo::details_lines(app.undo_view.as_ref()?),
        Mode::Refs => refs::details_lines(app.refs.as_ref().filter(|refs| refs.selected().is_some())?),
        Mode::Reflog => {
            let view = app.reflog.as_ref()?;
            reflog::details_lines(view, view.selected()?)
        }
        Mode::Compare => compare::details_lines(app.compare.as_ref()?),
        _ => return None,
    };
    (!lines.is_empty()).then(|| lines.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))
}

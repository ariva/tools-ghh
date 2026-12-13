//! Stack-based navigation between screens and popups.
//!
//! The app is always in exactly one [`Mode`]. Modes form a stack: the bottom
//! entry is the root screen, and every entry above it is a screen or popup
//! opened from the one below (e.g. `Staging` → `EditCommitMessage` →
//! `Confirm`). Closing the top entry returns to the entry underneath it, so
//! call sites never need to remember *where to go back to* — the stack does.
//!
//! Rules of thumb for call sites:
//! - Opening a screen/popup on top of the current one: [`Navigator::push`].
//! - Closing the current screen/popup ("Esc", "Cancel"): [`Navigator::pop`].
//! - Finishing a whole flow (commit created, squash done): [`Navigator::reset`].

use crate::app::models::Mode;

/// The stack of open screens and popups. Never empty: the root entry
/// stays whatever is closed.
pub struct Navigator {
    /// Bottom first; the last entry is the active mode.
    stack: Vec<Mode>,
    /// Setting `advanced_git_user`: every question opens with Yes
    /// preselected, whatever its caller asks for.
    pub yes_preselected: bool,
}

impl Default for Navigator {
    fn default() -> Self {
        Self::new()
    }
}

impl Navigator {
    /// Start at the root screen (`Mode::Normal`, the commit list).
    pub fn new() -> Self {
        Self {
            stack: vec![Mode::Normal],
            yes_preselected: false,
        }
    }

    /// The active mode (top of the stack).
    pub fn mode(&self) -> &Mode {
        self.stack.last().expect("navigation stack is never empty")
    }

    /// Mutable access to the active mode (e.g. toggling the Yes/No selection
    /// inside `Mode::Confirm`).
    pub fn mode_mut(&mut self) -> &mut Mode {
        self.stack
            .last_mut()
            .expect("navigation stack is never empty")
    }

    /// Open `mode` on top of the current screen/popup.
    pub fn push(&mut self, mode: Mode) {
        // Here and not at the callers: every question comes through this.
        let mode = match mode {
            Mode::Confirm(action, _) if self.yes_preselected => Mode::Confirm(action, true),
            other => other,
        };
        self.stack.push(mode);
    }

    /// Close the active screen/popup and return it; the mode underneath
    /// becomes active again. The root entry cannot be popped.
    pub fn pop(&mut self) -> Option<Mode> {
        if self.stack.len() > 1 {
            self.stack.pop()
        } else {
            None
        }
    }

    /// Drop the whole stack and make `mode` the new root. Used when a flow
    /// finishes and the app returns to a known base state.
    pub fn reset(&mut self, mode: Mode) {
        self.stack.clear();
        self.stack.push(mode);
    }

    /// Every open mode, bottom first: for what must hold while a popup
    /// is open anywhere, not only on top.
    pub fn modes(&self) -> impl Iterator<Item = &Mode> {
        self.stack.iter()
    }

    /// Current stack depth (1 = only the root screen).
    #[cfg(test)]
    pub fn depth(&self) -> usize {
        self.stack.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::models::ConfirmAction;

    #[test]
    fn starts_at_normal_root() {
        let nav = Navigator::new();
        assert_eq!(*nav.mode(), Mode::Normal);
        assert_eq!(nav.depth(), 1);
    }

    #[test]
    fn push_and_pop_restore_previous_mode() {
        let mut nav = Navigator::new();
        nav.push(Mode::Staging);
        nav.push(Mode::EditCommitMessage);
        assert_eq!(*nav.mode(), Mode::EditCommitMessage);

        assert_eq!(nav.pop(), Some(Mode::EditCommitMessage));
        assert_eq!(*nav.mode(), Mode::Staging);
        assert_eq!(nav.pop(), Some(Mode::Staging));
        assert_eq!(*nav.mode(), Mode::Normal);
    }

    #[test]
    fn root_cannot_be_popped() {
        let mut nav = Navigator::new();
        assert_eq!(nav.pop(), None);
        assert_eq!(*nav.mode(), Mode::Normal);
    }

    /// Closing a question opened from a popup returns to that popup, not
    /// to the screen under it.
    #[test]
    fn confirm_cancel_returns_to_opener() {
        // Staging → message editor → confirm-discard; cancelling the confirm
        // must land back in the message editor, not in staging.
        let mut nav = Navigator::new();
        nav.push(Mode::Staging);
        nav.push(Mode::EditCommitMessage);
        nav.push(Mode::Confirm(
            ConfirmAction::DiscardStagingMessageEditor,
            false,
        ));

        let popped = nav.pop();
        assert!(matches!(popped, Some(Mode::Confirm(..))));
        assert_eq!(*nav.mode(), Mode::EditCommitMessage);
    }

    /// `reset` leaves one entry, whatever was open.
    #[test]
    fn reset_clears_overlays() {
        let mut nav = Navigator::new();
        nav.push(Mode::Squash);
        nav.push(Mode::SquashMessage);
        nav.reset(Mode::Normal);
        assert_eq!(*nav.mode(), Mode::Normal);
        assert_eq!(nav.depth(), 1);
    }

    /// `yes_preselected`: a question opens on Yes, a DANGER one too;
    /// what is no question is pushed as it is.
    #[test]
    fn yes_is_preselected_on_every_question_when_set() {
        let mut nav = Navigator::new();
        nav.push(Mode::Confirm(ConfirmAction::SaveEdit, false));
        assert!(matches!(nav.mode(), Mode::Confirm(_, false)));

        nav.yes_preselected = true;
        assert!(ConfirmAction::SaveEdit.is_dangerous());
        nav.push(Mode::Confirm(ConfirmAction::SaveEdit, false));
        assert!(matches!(nav.mode(), Mode::Confirm(_, true)));
        nav.push(Mode::Confirm(ConfirmAction::DiscardStagingMessageEditor, false));
        assert!(matches!(nav.mode(), Mode::Confirm(_, true)));
        nav.push(Mode::Staging);
        assert_eq!(*nav.mode(), Mode::Staging);
    }

    /// A change made through `mode_mut` (here: Yes to No) is seen by `mode`.
    #[test]
    fn mode_mut_edits_top_entry() {
        let mut nav = Navigator::new();
        nav.push(Mode::Confirm(ConfirmAction::SaveEdit, true));
        if let Mode::Confirm(_, yes) = nav.mode_mut() {
            *yes = false;
        }
        assert!(matches!(nav.mode(), Mode::Confirm(_, false)));
    }
}

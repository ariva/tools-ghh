//! History and completion of what is typed: the name popups (branch, tag)
//! and the message editors. The list, the matching and the walk are in
//! `app/editor/history.rs`; here they meet the popups and the settings.

use crate::app::App;
use crate::app::editor::MultilineEditor;
use crate::app::editor::history::{InputHistory, InputKind, Walk, candidates, shortest_first};
use crate::app::features::ref_actions::RefChoice;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// What is offered under an input: either where a walk is, or the
/// candidates for what is typed (as the search popup shows suggestions).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Offer {
    /// The text is code, not a message: the editor popup shows tabs and
    /// no line as a comment, and Tab is a tab there.
    pub code: bool,
    /// A walk is on: where it is ("history 3 / 12") and its keys. The row
    /// shows this instead of candidates.
    pub walking: Option<String>,
    /// What the input could be completed to, best match first.
    pub candidates: Vec<String>,
    /// The text the candidates were found for.
    pub typed: String,
    /// The most characters of one candidate that are shown
    /// (`suggestion_width`); 0: the default.
    pub limit: usize,
    /// What is said about the typed text itself, before the candidates:
    /// the add popup of the Repositories view says what is at the path.
    pub note: Option<(Note, String)>,
    /// The candidates that are git repositories: drawn green.
    pub repositories: Vec<String>,
    /// The first candidate shown: a click on `...` goes on from the last
    /// one that had room.
    pub start: usize,
}

/// How a note of an `Offer` is meant, which is its colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Note {
    /// What was hoped for is there (green).
    Good,
    /// Nothing wrong yet (gray).
    Quiet,
    /// What is typed cannot be taken (red).
    Bad,
}

/// `suggestion_width` when the settings say nothing.
pub const SUGGESTION_WIDTH: usize = 40;

/// The earlier messages, then the subjects of the repository's commits,
/// whose first line starts with `typed` (case ignored): each once, whole
/// (a message of the history has its body), not `typed` itself. The
/// shortest subject first.
fn messages_starting_with(history: &InputHistory, existing: &[String], typed: &str) -> Vec<String> {
    let lower = typed.to_lowercase();
    let mut seen = std::collections::HashSet::new();
    let found = (history.entries(InputKind::Message).iter().chain(existing))
        .map(|message| message.trim().to_string())
        .filter(|message| {
            let subject = message.lines().next().unwrap_or("");
            subject.to_lowercase().starts_with(&lower) && message != typed
        })
        .filter(|message| seen.insert(message.clone()))
        .collect();
    shortest_first(found, typed)
}

/// The first line of a message.
fn subject_of(message: &str) -> &str {
    message.lines().next().unwrap_or("")
}

/// The history a popup's input belongs to; `None`: an input without one
/// (an upstream to track), or a popup without an input.
pub(crate) fn kind_of(choice: &RefChoice) -> Option<InputKind> {
    let (label, _) = choice.input.as_ref()?;
    let title = choice.title.as_str();
    if label == "Message" {
        Some(InputKind::Message)
    } else if title == "New tag" || title.starts_with("Rename tag") {
        Some(InputKind::Tag)
    } else if title == "New branch" || title.starts_with("Rename branch") || label == "Local branch" {
        Some(InputKind::Branch)
    } else {
        None
    }
}

impl App {
    /// Read the history of this repository (`input_history` of the
    /// settings; never in a replayed run, which starts the same each time).
    pub(crate) fn load_input_history(&mut self) {
        let resolved = &self.settings.resolved;
        let on = self.interactive && resolved.input_history != Some(false);
        self.input_history = InputHistory::load(&self.repo_path, on, resolved.input_history_keep);
    }

    /// What the repository itself offers for `kind`, when the settings
    /// say to complete from it (`complete_from_repo`): commit subjects of
    /// the loaded list, branch names, tag names.
    pub(crate) fn existing_inputs(&self, kind: InputKind) -> Vec<String> {
        if self.settings.resolved.complete_from_repo != Some(true) {
            return Vec::new();
        }
        // Bounded: typing must never wait for a long history.
        const MOST: usize = 500;
        let mut seen = std::collections::HashSet::new();
        match kind {
            // The repository has no searches of its own to offer.
            InputKind::Find | InputKind::Go => Vec::new(),
            InputKind::Message => (self.commits.iter())
                .map(|commit| commit.message.lines().next().unwrap_or("").trim().to_string())
                .filter(|subject| !subject.is_empty() && seen.insert(subject.clone()))
                .take(MOST)
                .collect(),
            InputKind::Branch | InputKind::Tag => {
                use crate::git::RefGroup;
                let refs = crate::git::list_refs(&self.repo_path).unwrap_or_default();
                (refs.iter())
                    .filter_map(|entry| match (kind, entry.group) {
                        (InputKind::Branch, RefGroup::Local) => Some(entry.name.clone()),
                        // `origin/feature/x` is the branch `feature/x`.
                        (InputKind::Branch, RefGroup::Remote) => {
                            entry.name.split_once('/').map(|(_, name)| name.to_string())
                        }
                        (InputKind::Tag, RefGroup::Tag) => Some(entry.name.clone()),
                        _ => None,
                    })
                    .filter(|name| name != "HEAD" && seen.insert(name.clone()))
                    .take(MOST)
                    .collect()
            }
        }
    }

    /// The candidates for `typed`: the history of `kind` first, then what
    /// the repository offers. The order of a walk.
    fn candidates_for(&self, kind: InputKind, typed: &str) -> Vec<String> {
        candidates(&self.input_history.entries(kind), &self.existing_inputs(kind), typed)
    }

    /// The candidates for `typed` as the row under the input shows them,
    /// which is the order `Tab` takes them in: the shortest first.
    fn suggestions_for(&self, kind: InputKind, typed: &str) -> Vec<String> {
        shortest_first(self.candidates_for(kind, typed), typed)
    }

    /// The first suggestion shown under an input whose text is `typed`:
    /// where a click on `...` has put it, 0 for any other text (and
    /// after any key, see `process_key`).
    fn offer_start(&self, typed: &str) -> usize {
        if self.offer_page.0 == typed { self.offer_page.1 } else { 0 }
    }

    /// `↑` / `↓` in a name popup: the next older / newer candidate into
    /// the input; back past the newest, what was typed.
    pub(crate) fn walk_choice(&mut self, older: bool) {
        let Some((kind, typed)) = (self.ref_choice.as_ref())
            .and_then(|choice| Some((kind_of(choice)?, choice.input.as_ref()?.1.clone())))
        else {
            return;
        };
        // The first step starts the walk: what is typed is its draft and its
        // filter.
        if self.input_walk.is_none() {
            self.input_walk = Some(Walk::new(typed.clone(), self.candidates_for(kind, &typed)));
        }
        let Some(walk) = self.input_walk.as_mut() else {
            return;
        };
        let text = match walk.step(older) {
            Some(text) => text.to_string(),
            None => walk.draft.clone(),
        };
        // Back at the draft: the walk is over.
        if walk.at.is_none() {
            self.input_walk = None;
        }
        if let Some(choice) = self.ref_choice.as_mut()
            && let Some((_, input)) = choice.input.as_mut()
        {
            *input = text;
            choice.cursor = input.chars().count();
            choice.error = None;
        }
    }

    /// `Tab` in a name popup: complete what is typed to the first
    /// candidate that starts with it. `false`: nothing to complete (the
    /// key is the popup's then).
    pub(crate) fn complete_choice(&mut self) -> bool {
        // The path of the add popup is completed from the folders on disk.
        if let Some(completed) = self.complete_path() {
            return completed;
        }
        let Some((kind, typed)) = (self.ref_choice.as_ref())
            .and_then(|choice| Some((kind_of(choice)?, choice.input.as_ref()?.1.clone())))
        else {
            return false;
        };
        // Nothing typed, or a walk is on: Tab is the popup's (its options).
        if typed.trim().is_empty() || self.input_walk.is_some() {
            return false;
        }
        let lower = typed.to_lowercase();
        let Some(found) = (self.suggestions_for(kind, &typed).into_iter())
            .find(|candidate| candidate.to_lowercase().starts_with(&lower))
        else {
            return false;
        };
        if let Some(choice) = self.ref_choice.as_mut()
            && let Some((_, input)) = choice.input.as_mut()
        {
            *input = found;
            choice.cursor = input.chars().count();
            choice.error = None;
        }
        true
    }

    /// `Ctrl+X` while a history entry is in the input: forget it.
    pub(crate) fn forget_walked_choice(&mut self) {
        let Some(kind) = self.ref_choice.as_ref().and_then(kind_of) else {
            return;
        };
        let Some(walk) = self.input_walk.take() else {
            return;
        };
        // The entry in the input is forgotten and the draft comes back.
        let Some(text) = walk.at.and_then(|at| walk.list.get(at)) else {
            return;
        };
        self.input_history.remove(kind, text);
        if let Some(choice) = self.ref_choice.as_mut()
            && let Some((_, input)) = choice.input.as_mut()
        {
            *input = walk.draft.clone();
            choice.cursor = input.chars().count();
        }
    }

    /// How many characters of a suggestion are shown (`suggestion_width`).
    fn suggestion_width(&self) -> usize {
        (self.settings.resolved.suggestion_width).unwrap_or(SUGGESTION_WIDTH).clamp(10, 200)
    }

    /// What the history offers for a popup's input, for the row under it.
    pub fn choice_offer(&self) -> Offer {
        let Some(choice) = self.ref_choice.as_ref() else {
            return Offer::default();
        };
        // A path: the folders it could go on with, found when it changed.
        if choice.title == crate::app::features::repos::ADD_TITLE {
            let offer = self.add_offer.as_ref().map(|(_, offer)| offer.clone()).unwrap_or_default();
            return Offer {
                limit: self.suggestion_width(),
                start: self.offer_start(&offer.typed),
                ..offer
            };
        }
        let Some(kind) = kind_of(choice) else {
            return Offer::default();
        };
        if let Some(label) = self.input_walk.as_ref().and_then(Walk::label) {
            return Offer {
                walking: Some(format!("{label}   \u{2191}\u{2193} walk   Ctrl+X forget   Esc back")),
                ..Default::default()
            };
        }
        let typed = choice.input.as_ref().map_or("", |(_, text)| text.as_str()).to_string();
        Offer {
            walking: None,
            candidates: self.suggestions_for(kind, &typed),
            start: self.offer_start(&typed),
            typed,
            limit: self.suggestion_width(),
            ..Default::default()
        }
    }

    /// What the history offers in a message editor, for the row over its
    /// buttons: where the walk is, or the subjects `Tab` would complete to.
    pub fn editor_offer(&self, editor: &MultilineEditor) -> Offer {
        if let Some(label) = self.input_walk.as_ref().and_then(Walk::label) {
            return Offer {
                walking: Some(format!("{label}   \u{2191}\u{2193} or Alt+p / Alt+n walk   any other key keeps it")),
                ..Default::default()
            };
        }
        let first = editor.lines.first().cloned().unwrap_or_default();
        let at_end = editor.cursor_line == 0 && editor.cursor_col >= first.chars().count();
        if !editor.insert_mode || !at_end || first.trim().is_empty() {
            return Offer::default();
        }
        // A round of Tab is on: the subjects of what was typed, not of
        // the candidate that is in the line now.
        let typed = match &self.subject_tab {
            Some((typed, _)) => typed.clone(),
            None => first,
        };
        let existing = self.existing_inputs(InputKind::Message);
        // The subject of each; a message that brings a body says so, and
        // says it whole: a long subject gives way, not the note.
        let limit = self.suggestion_width();
        let candidates = (messages_starting_with(&self.input_history, &existing, &typed).iter())
            .map(|message| match message.lines().count() {
                0 | 1 => message.clone(),
                lines => {
                    let note = format!(" (+{} lines)", lines - 1);
                    let room = limit.saturating_sub(note.chars().count()).max(4);
                    format!("{}{note}", crate::ui::helpers::truncate(subject_of(message), room))
                }
            })
            .collect();
        Offer {
            walking: None,
            candidates,
            start: self.offer_start(&typed),
            typed,
            limit: self.suggestion_width(),
            ..Default::default()
        }
    }

    /// A left click on the row of suggestions of the popup that is open
    /// (a message editor, or a popup with an input). A suggestion goes
    /// into the input, as `Tab` on it; `...` shows the next ones, `...`
    /// before them the ones before. `false`: the click was not on one.
    pub(crate) fn click_offer(&mut self, column: u16, row: u16) -> bool {
        use crate::app::layout::{OfferHit, offer_hit_in};
        let Some((area, offer)) = self.offer_row() else {
            return false;
        };
        if row != area.y || column < area.x || column >= area.right() {
            return false;
        }
        match offer_hit_in(&offer, usize::from(area.width), usize::from(column - area.x)) {
            Some(OfferHit::Page(start)) => self.offer_page = (offer.typed, start),
            Some(OfferHit::Candidate(index)) => self.take_suggestion(&offer, index),
            None => return false,
        }
        true
    }

    /// Suggestion `index` of `offer` into the input it stands under.
    fn take_suggestion(&mut self, offer: &Offer, index: usize) {
        use crate::app::models::Mode;
        if !matches!(self.mode(), Mode::RefChoice) {
            // A message: the subject, and its body where `Tab` brings it.
            let existing = self.existing_inputs(InputKind::Message);
            let editor = match self.mode() {
                Mode::SquashMessage => self.squash_msg.as_mut().map(|state| &mut state.editor),
                _ => self.commit_msg_editor.as_mut(),
            };
            if let Some(editor) = editor {
                let pick = Some((offer.typed.clone(), index));
                complete_subject(editor, &mut self.subject_tab, &self.input_history, &existing, pick);
            }
            return;
        }
        let Some(candidate) = offer.candidates.get(index) else {
            return;
        };
        let Some(choice) = self.ref_choice.as_mut() else {
            return;
        };
        let path = choice.title == crate::app::features::repos::ADD_TITLE;
        if let Some((_, input)) = choice.input.as_mut() {
            *input = match path {
                // A folder: after the folders typed before it.
                true => format!("{}{candidate}", crate::app::features::repos::split_typed(input).0),
                false => candidate.clone(),
            };
            choice.cursor = input.chars().count();
            choice.error = None;
        }
        self.input_walk = None;
        self.refresh_path_offer();
    }

    /// A message was used for a commit (or a squash, or an edit).
    pub(crate) fn remember_message(&mut self, message: &str) {
        self.input_history.add(InputKind::Message, message);
        self.input_walk = None;
    }

    /// "Edit Commit Message", with where the walk is: the title of a
    /// message editor.
    pub fn editor_title(&self, title: &str) -> String {
        match self.input_walk.as_ref().and_then(Walk::label) {
            Some(label) => format!("{title}  ({label})"),
            None => title.to_string(),
        }
    }
}

/// The history keys of a message editor, tried before its own keys.
/// Returns `true` when the key was one of them.
///
/// - `Alt+p` / `Alt+n` walk earlier messages; with text typed, only those
///   that have the words of the cursor's line.
/// - `↑` / `↓` do the same from an empty message, until another key is
///   pressed: that key keeps the entry shown and gives the arrows back to
///   the cursor.
/// - `Tab` at the end of the first line (edit mode) completes to an
///   earlier message whose subject starts with what is typed; a body
///   already written stays. Nothing to complete: not a history key.
pub(crate) fn message_history_key(
    editor: &mut MultilineEditor,
    walk: &mut Option<Walk>,
    subject_tab: &mut Option<(String, usize)>,
    history: &InputHistory,
    existing: &[String],
    key: KeyEvent,
) -> bool {
    if key.code == KeyCode::Tab && key.modifiers == KeyModifiers::NONE {
        return complete_subject(editor, subject_tab, history, existing, None);
    }
    // Any other key ends a round of completions.
    *subject_tab = None;
    let text = editor.text();
    // The editor still holds exactly the entry the walk put there.
    let untouched = (walk.as_ref())
        .and_then(|walk| walk.at.map(|at| walk.list[at] == text))
        .unwrap_or(false);
    // Edited since the walk put it there: it is a draft of its own now.
    if walk.is_some() && !untouched {
        *walk = None;
    }
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let plain = key.modifiers == KeyModifiers::NONE;
    // The arrows walk while the message is empty, and for as long as the
    // walk goes on: an entry of several lines must not stop it. Any other
    // key ends the walk and keeps the entry — from then on the arrows
    // move the cursor in it, as in every message that is being written.
    let walking = walk.is_some();
    let empty = text.trim().is_empty();
    let older = match key.code {
        KeyCode::Char('p') if alt => true,
        KeyCode::Char('n') if alt => false,
        KeyCode::Up if plain && (walking || empty) => true,
        KeyCode::Down if plain && (walking || empty) => false,
        _ => {
            *walk = None;
            return false;
        }
    };
    if walk.is_none() {
        // Filtered by the line the cursor is on, when something is typed.
        let typed = match text.trim().is_empty() {
            true => String::new(),
            false => editor.lines.get(editor.cursor_line).cloned().unwrap_or_default(),
        };
        *walk = Some(Walk::new(text.clone(), candidates(&history.entries(InputKind::Message), existing, &typed)));
    }
    let Some(state) = walk.as_mut() else {
        return true;
    };
    let next = match state.step(older) {
        Some(found) => found.to_string(),
        None => state.draft.clone(),
    };
    if state.at.is_none() {
        *walk = None;
    }
    // At the end of the first line: the next ↑ goes on walking.
    editor.set_text(&next);
    true
}

/// `Tab` on the subject line (see `message_history_key`). `subject_tab`
/// holds what was typed and which candidate is shown, between two Tabs.
/// `pick`: a click on a suggestion, what it was shown for and which one
/// it is; the round goes on from there.
pub(crate) fn complete_subject(
    editor: &mut MultilineEditor,
    subject_tab: &mut Option<(String, usize)>,
    history: &InputHistory,
    existing: &[String],
    pick: Option<(String, usize)>,
) -> bool {
    let first = editor.lines.first().cloned().unwrap_or_default();
    let at_end = editor.cursor_line == 0 && editor.cursor_col >= first.chars().count();
    if !editor.insert_mode || !at_end || first.trim().is_empty() {
        *subject_tab = None;
        return false;
    }
    let messages = |typed: &str| messages_starting_with(history, existing, typed);
    // Going on with a round: the first line is the subject of the
    // candidate the last Tab put there.
    let going_on = (subject_tab.as_ref())
        .filter(|(typed, shown)| messages(typed).get(*shown).map(|m| subject_of(m)) == Some(first.as_str()))
        .cloned();
    let (typed, next) = match (pick, &going_on) {
        (Some(pick), _) => pick,
        (None, Some((typed, shown))) => (typed.clone(), shown + 1),
        (None, None) => (first.clone(), 0),
    };
    let found = messages(&typed);
    if found.is_empty() {
        *subject_tab = None;
        return false;
    }
    // Past the last candidate: the first one again.
    let next = next % found.len();
    // The whole message comes — subject and body — while there is nothing
    // of the user's own under the first line: only that line was typed,
    // or what is there is the candidate of the last Tab, untouched. A
    // body the user wrote stays: then only the subject is completed.
    let text = editor.text();
    let own_body = match &going_on {
        Some((typed, shown)) => messages(typed).get(*shown).is_none_or(|shown| *shown != text.trim()),
        None => editor.lines.iter().skip(1).any(|line| !line.trim().is_empty()),
    };
    if own_body {
        editor.lines[0] = subject_of(&found[next]).to_string();
    } else {
        editor.set_text(&found[next]);
    }
    // At the end of the first line: the next Tab goes on with the round.
    editor.cursor_line = 0;
    editor.cursor_col = editor.line_len();
    *subject_tab = Some((typed, next));
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::models::Mode;
    use crate::git::refs::testing::repo;
    use crate::git::RefGroup;

    /// An interactive app (the history is kept only then) on a fresh test
    /// repository, the local branches list open.
    fn app(name: &str) -> (App, std::path::PathBuf) {
        let dir = repo(name);
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        app.interactive = true;
        app.load_input_history();
        app.enter_refs(RefGroup::Local);
        (app, dir)
    }

    fn press(app: &mut App, code: KeyCode) {
        app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    /// A key with modifiers (Ctrl+Down, Alt+p).
    fn chord(app: &mut App, code: KeyCode, modifiers: KeyModifiers) {
        app.process_key(KeyEvent::new(code, modifiers));
    }

    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            press(app, KeyCode::Char(c));
        }
    }

    /// The text in the input of the open popup.
    fn input(app: &App) -> String {
        app.ref_choice.as_ref().unwrap().input.as_ref().unwrap().1.clone()
    }

    /// A branch name that was accepted comes back with Up in the next
    /// "New branch"; typing filters; Down ends on what was typed; Tab
    /// completes; a cancelled popup adds nothing; Ctrl+X forgets.
    #[test]
    fn branch_names_are_walked_and_completed() {
        let (mut app, dir) = app("inputs-branch");
        for name in ["feature/coupons", "fix/rounding"] {
            press(&mut app, KeyCode::Char('B'));
            type_text(&mut app, name);
            // "Create only": the second option, reached with Ctrl+Down
            // now that the arrows walk the history.
            chord(&mut app, KeyCode::Down, KeyModifiers::CONTROL);
            press(&mut app, KeyCode::Enter);
            assert!(matches!(app.mode(), Mode::Refs), "{:?}", app.ref_choice.as_ref().map(|c| c.error.clone()));
        }
        press(&mut app, KeyCode::Char('B'));
        type_text(&mut app, "never-made");
        press(&mut app, KeyCode::Esc);
        assert_eq!(
            app.input_history.entries(InputKind::Branch),
            ["fix/rounding", "feature/coupons"],
            "newest first, the cancelled one is not there"
        );

        press(&mut app, KeyCode::Char('B'));
        assert_eq!(app.choice_offer().candidates, ["fix/rounding", "feature/coupons"]);
        press(&mut app, KeyCode::Up);
        assert_eq!(input(&app), "fix/rounding");
        assert!(app.choice_offer().walking.is_some_and(|label| label.starts_with("history 1 / 2")));
        press(&mut app, KeyCode::Up);
        assert_eq!(input(&app), "feature/coupons");
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        assert_eq!(input(&app), "", "back on what was typed: nothing");

        // Typed: only what matches; Esc gives the draft back, then closes.
        type_text(&mut app, "coup");
        press(&mut app, KeyCode::Up);
        assert_eq!(input(&app), "feature/coupons");
        press(&mut app, KeyCode::Up);
        assert_eq!(input(&app), "feature/coupons", "the only match");
        press(&mut app, KeyCode::Esc);
        assert_eq!(input(&app), "coup");
        assert!(matches!(app.mode(), Mode::RefChoice));

        // Tab completes what starts with the text; else it is the popup's.
        for _ in 0..4 {
            press(&mut app, KeyCode::Backspace);
        }
        type_text(&mut app, "fix");
        press(&mut app, KeyCode::Tab);
        assert_eq!(input(&app), "fix/rounding");
        let selected = app.ref_choice.as_ref().unwrap().selected;
        press(&mut app, KeyCode::Tab);
        assert_ne!(app.ref_choice.as_ref().unwrap().selected, selected, "nothing to complete: the options");

        // Ctrl+X on a walked entry forgets it.
        chord(&mut app, KeyCode::Char('u'), KeyModifiers::CONTROL);
        press(&mut app, KeyCode::Up);
        assert_eq!(input(&app), "fix/rounding");
        chord(&mut app, KeyCode::Char('x'), KeyModifiers::CONTROL);
        assert_eq!(app.input_history.entries(InputKind::Branch), ["feature/coupons"]);
        // On disk, for the next run.
        let again = InputHistory::load(&dir, true, None);
        assert_eq!(again.entries(InputKind::Branch), ["feature/coupons"]);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// What is on the screen, row by row, and where `text` starts on it.
    fn find_on_screen(app: &mut App, text: &str) -> (u16, u16) {
        use ratatui::{Terminal, backend::TestBackend};
        // The size the mouse is tested against in tests (`screen_area`).
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| crate::ui::renderer::render(frame, app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let rows: Vec<String> =
            (0..24).map(|y| (0..80).map(|x| buffer[(x, y)].symbol().to_string()).collect()).collect();
        let found = (rows.iter().enumerate())
            .find_map(|(y, row)| Some((row.find(text)?, y)))
            .unwrap_or_else(|| panic!("{text:?} is not on the screen:\n{}", rows.join("\n")));
        // Cells, not bytes: the border before it is not ASCII.
        (rows[found.1][..found.0].chars().count() as u16, found.1 as u16)
    }

    fn click(app: &mut App, column: u16, row: u16) {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row,
            modifiers: KeyModifiers::NONE,
        });
    }

    /// Under the name of a new branch: the shortest match is first and is
    /// what Tab gives; a click on a suggestion puts it into the input,
    /// a click on `...` shows the next ones and `...` before them the
    /// first ones again; the answers take no click.
    #[test]
    fn suggestions_of_a_name_are_short_first_and_take_clicks() {
        let (mut app, dir) = app("inputs-click");
        for n in 1..=9 {
            app.input_history.add(InputKind::Branch, &format!("feature/number-{n}"));
        }
        app.input_history.add(InputKind::Branch, "feature/much-longer-than-the-others");
        app.input_history.add(InputKind::Branch, "feat/x");
        app.input_history.add(InputKind::Branch, "a-feat");
        press(&mut app, KeyCode::Char('B'));
        type_text(&mut app, "fea");
        let offered = app.choice_offer().candidates;
        assert_eq!(offered[..2], ["feat/x", "feature/number-9"], "shortest first, then the newer one");
        assert_eq!(offered[offered.len() - 2..], ["feature/much-longer-than-the-others", "a-feat"]);
        // The walk is one through time: newest first, as before.
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Up);
        assert_eq!(input(&app), "feature/much-longer-than-the-others");
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Tab);
        assert_eq!(input(&app), "feat/x", "Tab: the first one shown");
        for _ in 0..3 {
            press(&mut app, KeyCode::Backspace);
        }
        assert_eq!(input(&app), "fea");

        // `...` after them: the next ones; before them: back.
        let (_, y) = find_on_screen(&mut app, "feature/number-8");
        let (more, _) = find_on_screen(&mut app, "...");
        click(&mut app, more + 1, y);
        assert_eq!(app.offer_page, ("fea".to_string(), 3));
        let (first, _) = find_on_screen(&mut app, "feature/number-7");
        let (back, _) = find_on_screen(&mut app, "...");
        assert_eq!(first, back + 6, "after the `...` that leads back");
        click(&mut app, back, y);
        assert_eq!(app.offer_page.1, 0);
        click(&mut app, more + 1, y);

        // The answers are for the keys.
        let selected = app.ref_choice.as_ref().unwrap().selected;
        let (cancel_x, cancel_y) = find_on_screen(&mut app, "Cancel");
        click(&mut app, cancel_x, cancel_y);
        assert!(matches!(app.mode(), Mode::RefChoice));
        assert_eq!(app.ref_choice.as_ref().unwrap().selected, selected);

        // A suggestion, where it is drawn.
        let (x, y) = find_on_screen(&mut app, "feature/number-6");
        click(&mut app, x - 1, y);
        assert_eq!(input(&app), "fea", "the gap before it");
        click(&mut app, x + 4, y);
        assert_eq!(input(&app), "feature/number-6");
        assert_eq!(app.ref_choice.as_ref().unwrap().cursor, 16);
        assert_eq!(app.choice_offer().start, 0, "another text: its first page");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Under a message: the shortest subject first; a click on one is
    /// Tab on it (the body comes along), and Tab goes on from there.
    #[test]
    fn suggestions_of_a_message_are_short_first_and_take_clicks() {
        let (mut app, dir) = app("inputs-click-message");
        app.input_history.add(InputKind::Message, "fix: cart");
        app.input_history.add(InputKind::Message, "fix: rounding of the total\n\nTotals use Decimal.");
        app.input_history.add(InputKind::Message, "fix typo");
        let mut editor = MultilineEditor::new("fix");
        editor.insert_mode = true;
        editor.cursor_col = 3;
        app.commit_msg_editor = Some(editor);
        app.nav.push(Mode::EditCommitField);
        let text = |app: &App| app.commit_msg_editor.as_ref().unwrap().text();
        let offered = app.editor_offer(app.commit_msg_editor.as_ref().unwrap()).candidates;
        assert_eq!(offered, ["fix typo", "fix: cart", "fix: rounding of the total (+2 lines)"]);

        // The long one is behind `...` in a popup this narrow.
        let (more, y) = find_on_screen(&mut app, "...");
        click(&mut app, more, y);
        let (x, y) = find_on_screen(&mut app, "fix: rounding of the total (+2 lines)");
        click(&mut app, x + 10, y);
        assert_eq!(text(&app), "fix: rounding of the total\n\nTotals use Decimal.");
        assert!(matches!(app.mode(), Mode::EditCommitField), "the editor stays open");
        // The round goes on: Tab is the next one, which is the first.
        press(&mut app, KeyCode::Tab);
        assert_eq!(text(&app), "fix typo");
        let (x, y) = find_on_screen(&mut app, "fix: cart");
        click(&mut app, x, y);
        assert_eq!(text(&app), "fix: cart");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// In the text of a message editor: a click puts the cursor where it
    /// is drawn, a drag selects (the row under the text says how much,
    /// and takes no click for a suggestion then), Shift with a click
    /// selects up to there; a second click on a cell selects the word, a
    /// third the line, a fourth everything.
    #[test]
    fn the_mouse_selects_text_in_a_message_editor() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        let (mut app, dir) = app("inputs-select");
        app.input_history.add(InputKind::Message, "fix: cart");
        let mut editor = MultilineEditor::new("fix: rounding of totals\n\nTotals use Decimal.");
        editor.insert_mode = true;
        app.commit_msg_editor = Some(editor);
        app.nav.push(Mode::EditCommitField);
        let mouse = |app: &mut App, kind, column, row, modifiers| {
            app.handle_mouse(MouseEvent { kind, column, row, modifiers });
        };
        let drag = MouseEventKind::Drag(MouseButton::Left);
        let down = MouseEventKind::Down(MouseButton::Left);
        let selected = |app: &App| app.commit_msg_editor.as_ref().unwrap().selected_text();
        let cursor = |app: &App| {
            let editor = app.commit_msg_editor.as_ref().unwrap();
            (editor.cursor_line, editor.cursor_col)
        };

        let (x, y) = find_on_screen(&mut app, "rounding");
        click(&mut app, x, y);
        assert_eq!((cursor(&app), selected(&app)), ((0, 5), None));
        mouse(&mut app, drag, x + 8, y, KeyModifiers::NONE);
        assert_eq!(selected(&app).as_deref(), Some("rounding"));
        find_on_screen(&mut app, "8 characters selected");
        assert!(app.offer_row().is_none(), "no suggestions under a selection");
        // The drag goes on over the lines below, and beside the text.
        mouse(&mut app, drag, 0, y + 2, KeyModifiers::NONE);
        assert_eq!(selected(&app).as_deref(), Some("rounding of totals\n\n"));
        find_on_screen(&mut app, "3 lines, 20 characters selected");
        // A click drops it; Shift with a click selects from the cursor.
        let (x, y) = find_on_screen(&mut app, "Decimal");
        click(&mut app, x, y);
        assert_eq!((cursor(&app), selected(&app)), ((2, 11), None));
        mouse(&mut app, down, x - 4, y, KeyModifiers::SHIFT);
        assert_eq!(selected(&app).as_deref(), Some("use "));
        // After the end of a line: its end. The click is one, not a
        // third one on the same cell.
        click(&mut app, x + 30, y - 2);
        assert_eq!(cursor(&app), (0, 23));
        // Word, line, all: clicks on one cell.
        let (x, y) = find_on_screen(&mut app, "totals");
        click(&mut app, x + 2, y);
        click(&mut app, x + 2, y);
        assert_eq!(selected(&app).as_deref(), Some("totals"));
        click(&mut app, x + 2, y);
        assert_eq!(selected(&app).as_deref(), Some("fix: rounding of totals"));
        click(&mut app, x + 2, y);
        assert_eq!(selected(&app).as_deref(), Some("fix: rounding of totals\n\nTotals use Decimal."));
        // Typed over: replaced; the editor is still open.
        press(&mut app, KeyCode::Char('x'));
        assert_eq!(app.commit_msg_editor.as_ref().unwrap().text(), "x");
        assert!(matches!(app.mode(), Mode::EditCommitField));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The one-line inputs: Shift with the arrows selects (by word with
    /// Ctrl), Ctrl+C copies and does not quit then, Ctrl+X cuts, typing
    /// replaces; in the name of a choice popup the mouse does the same
    /// (press, drag, a second press: all). The selection does not live on
    /// in the next popup.
    #[test]
    fn a_part_of_a_one_line_input_is_selected_copied_and_cut() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        let (mut app, dir) = app("inputs-line-select");
        let shift = KeyModifiers::SHIFT;
        // ── The name of a new branch ──
        press(&mut app, KeyCode::Char('B'));
        type_text(&mut app, "feature/search");
        chord(&mut app, KeyCode::Left, shift | KeyModifiers::CONTROL);
        assert_eq!(app.input_anchor, Some(14));
        assert_eq!(app.ref_choice.as_ref().unwrap().cursor, 8);
        chord(&mut app, KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(matches!(app.mode(), Mode::RefChoice), "copies, does not quit");
        assert!(app.status_message.is_some());
        assert_eq!(input(&app), "feature/search");
        chord(&mut app, KeyCode::Char('x'), KeyModifiers::CONTROL);
        assert_eq!((input(&app), app.input_anchor), ("feature/".to_string(), None));
        type_text(&mut app, "find");
        // The mouse: a press puts the cursor, a drag selects, typing replaces.
        let (x, y) = find_on_screen(&mut app, "feature/find");
        click(&mut app, x + 8, y);
        assert_eq!((app.ref_choice.as_ref().unwrap().cursor, app.input_anchor), (8, None));
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: x + 40,
            row: y + 1,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!((app.ref_choice.as_ref().unwrap().cursor, app.input_anchor), (12, Some(8)));
        find_on_screen(&mut app, "feature/find");
        type_text(&mut app, "x");
        assert_eq!(input(&app), "feature/x");
        // A second press on the cell: all of it; Backspace empties the input.
        click(&mut app, x + 2, y);
        click(&mut app, x + 2, y);
        assert_eq!((app.ref_choice.as_ref().unwrap().cursor, app.input_anchor), (9, Some(0)));
        press(&mut app, KeyCode::Backspace);
        assert_eq!(input(&app), "");
        // Selected, then the popup is closed: nothing is selected in the next one.
        type_text(&mut app, "abc");
        chord(&mut app, KeyCode::Home, shift);
        assert_eq!(app.input_anchor, Some(3));
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.input_anchor, None);

        // ── A field of the search popup ──
        app.open_search();
        type_text(&mut app, "alice bob");
        chord(&mut app, KeyCode::Left, shift | KeyModifiers::CONTROL);
        chord(&mut app, KeyCode::Char('x'), KeyModifiers::CONTROL);
        assert_eq!((app.search.value(app.search.field), app.search.cursor), ("alice ", 6));
        chord(&mut app, KeyCode::Home, shift);
        type_text(&mut app, "z");
        assert_eq!(app.search.value(app.search.field), "z");
        press(&mut app, KeyCode::Esc);

        // ── The author of the Edit popup ──
        app.edit = Some(crate::app::features::edit::EditState {
            field: crate::app::EditField::AuthorName,
            message: "fix".into(),
            author_name: "Alice Smith".into(),
            author_email: "a@example.com".into(),
            date: "2020-12-25 18:31".into(),
            offset_minutes: 0,
            cursor: 11,
        });
        app.nav.push(Mode::Edit);
        let author = |app: &App| app.edit.as_ref().unwrap().author_name.clone();
        let before = author(&app);
        chord(&mut app, KeyCode::Left, shift);
        chord(&mut app, KeyCode::Left, shift);
        chord(&mut app, KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(author(&app), before, "a copy changes nothing");
        press(&mut app, KeyCode::Delete);
        assert_eq!(author(&app), before[..before.len() - 2]);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A right click where text is typed: the menu copies what is selected
    /// there and, in a message editor, the whole text. A press on an entry
    /// and the keys of the menu leave the cursor and the selection of the
    /// input behind it alone.
    #[test]
    fn the_menu_of_an_input_copies_the_selection_and_the_whole_text() {
        use crate::app::models::ContextMenuAction::{CopySelection, CopyWholeText, PasteClipboard};
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        let (mut app, dir) = app("inputs-menu-copy");
        let right_click = |app: &mut App, column, row| {
            app.handle_mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Right),
                column,
                row,
                modifiers: KeyModifiers::NONE,
            });
        };
        let entries = |app: &App| app.context_menu.as_ref().map(|menu| menu.actions.clone()).unwrap_or_default();
        // What the status line says after a copy (no clipboard on a
        // machine without a display).
        let said = |app: &App, copied: &str| {
            let status = app.status_message.clone().unwrap_or_default();
            assert!(status == copied || status == "Clipboard copy unavailable.", "{status:?}");
        };

        // ── A message editor ──
        let mut editor = MultilineEditor::new("fix: rounding of totals\n\nTotals use Decimal.");
        editor.insert_mode = true;
        app.commit_msg_editor = Some(editor);
        app.nav.push(Mode::EditCommitField);
        let selected = |app: &App| app.commit_msg_editor.as_ref().unwrap().selected_text();
        let (x, y) = find_on_screen(&mut app, "rounding");
        // Nothing selected: the whole text and the paste.
        right_click(&mut app, x, y);
        assert_eq!(entries(&app), [CopyWholeText, PasteClipboard]);
        press(&mut app, KeyCode::Esc);
        assert!(app.context_menu.is_none() && matches!(app.mode(), Mode::EditCommitField));
        // A word selected: it is offered first.
        click(&mut app, x, y);
        click(&mut app, x, y);
        assert_eq!(selected(&app).as_deref(), Some("rounding"));
        right_click(&mut app, x + 2, y);
        assert_eq!(entries(&app), [CopySelection, CopyWholeText, PasteClipboard]);
        assert_eq!(selected(&app).as_deref(), Some("rounding"), "the right click keeps it");
        // A press on the entry, which lies over the text: the entry runs,
        // the text under it takes no click.
        let menu = app.context_menu_rect().unwrap();
        click(&mut app, menu.x + 3, menu.y + 1);
        assert!(app.context_menu.is_none());
        said(&app, "Copied 8 characters to clipboard.");
        assert_eq!(selected(&app).as_deref(), Some("rounding"), "copied: still selected");
        // The whole text, by its number.
        right_click(&mut app, x + 2, y);
        press(&mut app, KeyCode::Char('1'));
        said(&app, "Copied the whole text, 44 characters, to clipboard.");
        app.commit_msg_editor = None;
        app.nav.pop();

        // ── The name of a new branch ──
        press(&mut app, KeyCode::Char('B'));
        type_text(&mut app, "feature/search");
        let (x, y) = find_on_screen(&mut app, "feature/search");
        right_click(&mut app, x, y);
        assert_eq!(entries(&app), [PasteClipboard], "nothing selected, one line");
        press(&mut app, KeyCode::Esc);
        chord(&mut app, KeyCode::Left, KeyModifiers::SHIFT | KeyModifiers::CONTROL);
        right_click(&mut app, x, y);
        assert_eq!(entries(&app), [CopySelection, PasteClipboard]);
        // The keys of the menu are its own: the selection is still there
        // when Enter runs the entry.
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Enter);
        said(&app, "Copied 6 characters to clipboard.");
        assert_eq!((input(&app), app.input_anchor), ("feature/search".to_string(), Some(14)));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// `complete_from_repo`: off, only what was typed is offered; on,
    /// the repository's branches and tags come after it.
    #[test]
    fn existing_names_are_offered_only_when_asked_for() {
        let (mut app, dir) = app("inputs-existing");
        assert!(app.existing_inputs(InputKind::Branch).is_empty());
        app.settings.resolved.complete_from_repo = Some(true);
        let branches = app.existing_inputs(InputKind::Branch);
        assert!(branches.contains(&"main".to_string()) && branches.contains(&"topic".to_string()), "{branches:?}");
        assert_eq!(branches.iter().filter(|name| *name == "topic").count(), 1, "local and remote: once");
        assert_eq!(app.existing_inputs(InputKind::Tag), ["v1", "v2"]);
        press(&mut app, KeyCode::Char('T'));
        press(&mut app, KeyCode::Up);
        assert_eq!(input(&app), "v1");
        // An existing name is refused as it is: it is something to build on.
        press(&mut app, KeyCode::Enter);
        assert!(app.ref_choice.as_ref().is_some_and(|choice| choice.error.is_some()));
        assert!(app.input_history.entries(InputKind::Tag).is_empty(), "refused: not remembered");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// In a message editor: Alt+p / Alt+n walk whole messages; Up does it
    /// only while the message is empty or an untouched entry — inside a
    /// message being written it moves the cursor; the draft comes back.
    #[test]
    fn messages_are_walked_without_taking_the_arrows() {
        let dir = std::env::temp_dir().join(format!("ghh-inputs-msg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git2::Repository::init(&dir).unwrap();
        let mut history = InputHistory::load(&dir, true, None);
        history.add(InputKind::Message, "Fix rounding\n\nTotals use Decimal.");
        history.add(InputKind::Message, "Add coupons");
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let alt = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT);
        let mut walk = None;
        let mut editor = MultilineEditor::new("");
        let step = |editor: &mut MultilineEditor, walk: &mut Option<Walk>, key| {
            message_history_key(editor, walk, &mut None, &history, &["Bump version".to_string()], key)
        };
        // Empty: Up walks, newest first; existing subjects come last.
        assert!(step(&mut editor, &mut walk, key(KeyCode::Up)));
        assert_eq!(editor.text(), "Add coupons");
        assert!(step(&mut editor, &mut walk, key(KeyCode::Up)));
        assert_eq!(editor.text(), "Fix rounding\n\nTotals use Decimal.");
        assert!(step(&mut editor, &mut walk, alt('p')));
        assert_eq!(editor.text(), "Bump version");
        assert!(step(&mut editor, &mut walk, alt('n')));
        assert!(step(&mut editor, &mut walk, alt('n')));
        assert!(step(&mut editor, &mut walk, alt('n')));
        assert_eq!(editor.text(), "", "back on the empty draft");
        assert!(walk.is_none());

        // A message being written: the arrows are the editor's.
        let mut editor = MultilineEditor::new("My subject\n\nround");
        assert!(!step(&mut editor, &mut walk, key(KeyCode::Up)));
        assert!(!step(&mut editor, &mut walk, key(KeyCode::Down)));
        // Alt+p filters by the line the cursor is on, and Alt+n gives
        // the draft back.
        editor.cursor_line = 2;
        assert!(step(&mut editor, &mut walk, alt('p')));
        assert_eq!(editor.text(), "Fix rounding\n\nTotals use Decimal.");
        assert!(step(&mut editor, &mut walk, alt('n')));
        assert_eq!(editor.text(), "My subject\n\nround");
        // While walking, the arrows go on walking, whatever line the
        // cursor is on in an entry of several lines.
        editor.cursor_line = 2;
        assert!(step(&mut editor, &mut walk, alt('p')));
        assert_eq!(editor.lines.len(), 3);
        assert!(step(&mut editor, &mut walk, key(KeyCode::Down)), "back to the draft");
        assert_eq!(editor.text(), "My subject\n\nround");
        // Another key keeps the entry and ends the walk: the arrows are
        // the cursor's again.
        editor.cursor_line = 2;
        assert!(step(&mut editor, &mut walk, alt('p')));
        assert!(!step(&mut editor, &mut walk, key(KeyCode::Right)));
        assert!(walk.is_none());
        assert!(!step(&mut editor, &mut walk, key(KeyCode::Up)));
        assert_eq!(editor.text(), "Fix rounding\n\nTotals use Decimal.");
        // Tab at the end of the subject line, in edit mode: the subject is
        // completed from earlier subjects; again: the next one, around.
        let mut round = None;
        let mut editor = MultilineEditor::new("");
        editor.insert_mode = true;
        let tab = |editor: &mut MultilineEditor, round: &mut Option<(String, usize)>| {
            let existing = ["Fix the build".to_string(), "Bump version".to_string()];
            message_history_key(editor, &mut None, round, &history, &existing, key(KeyCode::Tab))
        };
        assert!(!tab(&mut editor, &mut round), "nothing typed: Tab is the buttons'");
        editor.lines[0] = "fix".into();
        editor.cursor_col = 3;
        assert!(tab(&mut editor, &mut round));
        assert_eq!(editor.text(), "Fix rounding\n\nTotals use Decimal.", "the whole message, body too");
        assert_eq!((editor.cursor_line, editor.cursor_col), (0, 12), "ready for the next Tab");
        assert!(tab(&mut editor, &mut round));
        assert_eq!(editor.text(), "Fix the build", "the next one replaces it whole");
        assert!(tab(&mut editor, &mut round));
        assert_eq!(editor.text(), "Fix rounding\n\nTotals use Decimal.", "around");
        // A body of one's own stays: only the subject is completed.
        let mut editor = MultilineEditor::new("fix\n\nmy own words");
        editor.insert_mode = true;
        editor.cursor_col = 3;
        let mut round = None;
        assert!(tab(&mut editor, &mut round));
        assert_eq!(editor.text(), "Fix rounding\n\nmy own words");
        assert!(tab(&mut editor, &mut round));
        assert_eq!(editor.text(), "Fix the build\n\nmy own words");
        // Nothing starts with it, the cursor elsewhere, view mode: not ours.
        editor.lines[0] = "zzz".into();
        editor.cursor_col = 3;
        assert!(!tab(&mut editor, &mut round));
        editor.lines[0] = "fix".into();
        editor.cursor_col = 1;
        assert!(!tab(&mut editor, &mut round));
        editor.cursor_col = 3;
        editor.insert_mode = false;
        assert!(!tab(&mut editor, &mut round));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

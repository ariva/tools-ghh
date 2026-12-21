//! The numbered views: `1` commit list, `2` branches (local and remote,
//! two views behind one item of the strip), `3` tags, `4` staging,
//! `5` stashes, `6` reflog; `i` the list of repositories, `u` undo list
//! and `o` options have a letter only. A key pressed in any of them goes
//! straight to another, leaving the current one the way its `Esc` does.

use crate::app::App;
use crate::app::features::diff_files::SideFocus;
use crate::app::features::refs::RefsFocus;
use crate::app::features::staging::StagingFocus;
use crate::app::models::{CommitListFocus, HintPane, Mode};
use crate::git::RefGroup;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// Label of each view, by its number: `VIEWS[0]` is view 1, key `1`.
/// The numbers inside are the order the views were added in, not the
/// order of the strip: Undo is view 7, Options 8, Repositories 9,
/// Reflog 10.
pub const VIEWS: [&str; 10] = [
    "List", "Local", "Remote", "Tags", "Staging", "Stashes", "Undo", "Options", "Repos", "Reflog",
];

/// Key of each view, by its number, as the strip shows it. Local and
/// Remote share `2`, the key of Branches. Undo, Options and Repositories
/// have a letter and no digit.
pub const VIEW_KEYS: [char; 10] = ['1', '2', '2', '3', '4', '5', 'u', 'o', 'i', '6'];

/// The views in the order of the strip: the digits, then Repositories,
/// Undo, Options last. Remote (3) has no item of its own: it is the
/// other half of Branches, the item of view 2.
pub const STRIP_ORDER: [usize; 9] = [1, 2, 4, 5, 6, 10, 9, 7, 8];

/// The view (1-10) the key the strip shows goes to. `2` is Local here;
/// pressed in Local it is Remote (`App::branches_view`).
pub fn view_of_key(key: char) -> Option<usize> {
    VIEW_KEYS.iter().position(|k| *k == key).map(|i| i + 1)
}

/// The view whose strip item stands for `view`: Remote is drawn and
/// clicked as Branches, the item of Local.
pub(crate) fn strip_item(view: usize) -> usize {
    if view == 3 { 2 } else { view }
}

/// What the strip calls the item of `view`.
pub(crate) fn strip_label(view: usize) -> &'static str {
    if view == 2 { "Branches" } else { VIEWS[view - 1] }
}

/// The view opens without a repository: Options and Repositories do.
pub(crate) fn opens_anywhere(view: usize) -> bool {
    matches!(view, 8 | 9)
}

/// What a click on the first screen row hits.
enum TitleHit {
    /// A view of the strip, by its number.
    View(usize),
    /// `‹…`: the page of hints before this one.
    PreviousHints,
    /// `…›`: the page of hints after this one.
    NextHints,
}

impl App {
    /// The view the screen is drawn for (1-10), also while a popup of that
    /// view is open on top of it.
    pub fn base_view(&self) -> usize {
        if self.reflog.is_some() {
            10
        } else if self.repos.is_some() {
            9
        } else if self.options.is_some() {
            8
        } else if self.staging.is_some() {
            5
        } else if self.stash.is_some() {
            6
        } else if self.undo_view.is_some() {
            7
        } else {
            match self.refs.as_ref().map(|refs| refs.group) {
                Some(RefGroup::Local) => 2,
                Some(RefGroup::Remote) => 3,
                Some(RefGroup::Tag) => 4,
                None => 1,
            }
        }
    }

    /// Keys of the commit list, most used first.
    fn commit_list_hints(&self) -> Vec<String> {
        let mut hints = vec![
            "h/?: help".into(),
            "/: search".into(),
            ":: go".into(),
            "v: diff".into(),
        ];
        // The panes beside the list have hints of their own: say how to
        // get there, once there is one to go to.
        if self.show_commit_diff || self.working_tree_selected() {
            hints.push("Tab: next pane".into());
        }
        if self.working_tree.counts().0 > 0 && !self.working_tree_selected() {
            hints.push("A: put staged into this commit".into());
        }
        hints.extend([
            "e: edit".into(),
            "C: squash".into(),
            "E: move".into(),
            "r: reload".into(),
            "f: fetch".into(),
            "F: pull".into(),
            "w: push up to here".into(),
            "W: stash".into(),
            "R: revert".into(),
            "D: delete commit".into(),
            "B: new branch".into(),
            "T: new tag".into(),
            "-: previous branch".into(),
            "U: undo".into(),
            format!("l: view {}", self.commit_list_view.label()),
            format!("O: order {}", self.commit_sort.label()),
            ".: menu".into(),
            "q: quit".into(),
        ]);
        // Marked: what the mark waits for comes first, else before the menu.
        let at = if self.compare_mark.is_some() { 1 } else { hints.len() - 2 };
        hints.insert(at, self.compare_key_hint().into());
        hints
    }

    /// The pane of view `view` that has the keys. A side pane that is
    /// not shown cannot have them: the list has.
    pub(crate) fn hint_pane(&self, view: usize) -> HintPane {
        if let Some(compare) = &self.compare {
            return match compare.side.side.focus {
                RefsFocus::Files => HintPane::Files,
                RefsFocus::Changes => HintPane::Diff,
                RefsFocus::List | RefsFocus::Commits => HintPane::Commits,
            };
        }
        let side = |focus: SideFocus| match focus {
            SideFocus::List => HintPane::List,
            SideFocus::Files => HintPane::Files,
            SideFocus::Changes => HintPane::Diff,
        };
        match view {
            1 => match self.commit_list_focus {
                CommitListFocus::Details if self.working_tree_selected() => HintPane::Details,
                CommitListFocus::DiffInfo if self.show_commit_diff => HintPane::Info,
                CommitListFocus::Files if self.show_commit_diff => HintPane::Files,
                CommitListFocus::Diff if self.show_commit_diff => HintPane::Diff,
                _ => HintPane::List,
            },
            2..=4 => match self.refs.as_ref().filter(|refs| !refs.side.hidden).map(|refs| refs.side.focus) {
                Some(RefsFocus::Commits) => HintPane::Commits,
                Some(RefsFocus::Files) => HintPane::Files,
                Some(RefsFocus::Changes) => HintPane::Diff,
                Some(RefsFocus::List) | None => HintPane::List,
            },
            5 => match self.staging.as_ref().map(|staging| staging.focus) {
                Some(StagingFocus::Diff) => HintPane::Diff,
                _ => HintPane::List,
            },
            6 => self.stash.as_ref().map_or(HintPane::List, |stash| side(stash.focus)),
            10 => (self.reflog.as_ref().filter(|view| !view.hide_changes))
                .map_or(HintPane::List, |view| side(view.focus)),
            7 => (self.undo_view.as_ref().filter(|view| !view.hide_changes))
                .map_or(HintPane::List, |view| side(view.focus)),
            9 => match self.repos.as_ref().filter(|view| !view.side.side.hidden).map(|view| view.side.side.focus) {
                Some(RefsFocus::Commits) => HintPane::Commits,
                Some(RefsFocus::Files) => HintPane::Files,
                Some(RefsFocus::Changes) => HintPane::Diff,
                Some(RefsFocus::List) | None => HintPane::List,
            },
            _ if self.options.as_ref().is_some_and(|options| options.button_focused) => HintPane::Button,
            _ => HintPane::List,
        }
    }

    /// Key hints of a pane beside the list: the keys that mean this pane,
    /// between the help and the ways out. The keys of the view that work
    /// from here too (`e` on the commit, `f`, the digits) are in the help.
    fn pane_hints(&self, view: usize, pane: HintPane) -> Vec<String> {
        // `n`, `z` and `Z` act only on a search that is kept.
        let in_diff = !self.diff_look.find.text.is_empty();
        let in_files = !self.diff_look.file_find.text.is_empty();
        let wrapped = self.settings.resolved.diff_wrap == Some(true);
        let folds = self.folds_untracked();
        // Staging: the diff has hunks to stage alone, and on which side.
        let hunks = (self.staging.as_ref()).filter(|staging| view == 5 && !staging.hunks.is_empty());
        let staged = (hunks.and_then(|staging| staging.selected_file()))
            .is_some_and(|file| file.stage_state == crate::git::StageState::Staged);
        // Nothing of a new file can be discarded: git has no copy.
        let new = (hunks.and_then(|staging| staging.selected_file()))
            .is_some_and(|file| file.stage_state == crate::git::StageState::Untracked);
        // Lines are picked: the keys that are about them, and no others.
        if let Some(staging) = hunks.filter(|staging| pane == HintPane::Diff && staging.pick.is_some()) {
            let lines = crate::app::features::staging::lines_words(staging.picked_count());
            let space = format!("Space: {} {lines}", if staged { "unstage" } else { "stage" });
            let discard = format!("x: discard {lines}");
            return ["h/?: help", &space, &discard, "Esc: the whole hunk", "Shift+\u{2191}/\u{2193}: more / fewer lines", "\u{2191}/\u{2193}: another line",
                "J/K: next / previous hunk", "Tab: next pane", "q: quit"]
            .into_iter()
            .filter(|hint| !(staged || new) || *hint != discard)
            .map(String::from)
            .collect();
        }
        // A line is marked in the commit list: the keys about it.
        let jumped = view == 1 && !self.jumps.is_empty();
        if view == 1 && pane == HintPane::Diff && self.marked_line().is_some() {
            return [("h/?: help", true), ("Enter: who wrote this line before", true), ("M: back", jumped),
                ("\u{2191}/\u{2193}: another line", true), ("Esc: drop the mark", true), (".: menu", true),
                ("Tab: next pane", true), ("q: quit", true)]
            .into_iter()
            .filter(|(_, shown)| *shown)
            .map(|(hint, _)| hint.to_string())
            .collect();
        }
        let own: &[(&str, bool)] = match pane {
            // Repositories view: a commit of another repository is not
            // cherry-picked; the other panes have the keys of every view.
            HintPane::Commits if view == 9 => {
                &[("j/k: select a commit", true), ("/: filter commits", true), (".: menu", true)]
            }
            HintPane::List => &[],
            HintPane::Info => &[
                ("j/k: scroll", true),
                ("PgUp/PgDn: page", true),
                ("g/G: top / end", true),
                (".: copy menu", true),
            ],
            HintPane::Commits => &[
                ("j/k: select a commit", true),
                ("c: cherry-pick", true),
                ("/: filter commits", true),
                (".: menu", true),
            ],
            HintPane::Files => &[
                ("j/k: pick a file", true),
                ("/: find a file", true),
                ("n/N: next / previous file found", in_files),
                ("z: only the files found", in_files),
                ("Z: drop the search", in_files),
                (".: menu of the file", true),
            ],
            HintPane::Diff => &[
                ("Space: stage hunk", hunks.is_some() && !staged && !new),
                ("Space: stage file", new),
                ("Space: unstage hunk", hunks.is_some() && staged),
                ("x: discard hunk", hunks.is_some() && !staged && !new),
                ("J/K: next / previous hunk", hunks.is_some() && !new),
                ("Shift+\u{2193}: pick lines", hunks.is_some()),
                ("Shift+\u{2193}: mark a line", view == 1),
                ("M: back", jumped),
                ("/: find in the diff", true),
                ("n/N: next / previous match", in_diff),
                ("z: only the matching lines", in_diff),
                ("Z: drop the search", in_diff),
                (":: go to line", true),
                ("j/k: scroll", true),
                ("PgUp/PgDn: page", true),
                ("g/G: top / end", true),
                ("~: wrap lines", true),
                ("#: line numbers", true),
                // Wrapped lines have nothing to the side.
                ("(/): sideways", !wrapped),
                (".: menu", true),
            ],
            HintPane::Details => &[
                ("j/k: scroll the files", true),
                ("PgUp/PgDn: page", true),
                ("Enter: staging", true),
                ("\\: untracked as folders", !folds),
                ("\\: untracked as files", folds),
            ],
            HintPane::Button => &[("Enter/Space: restore default settings", true)],
        };
        let back = if view == 5 { "Esc: back to the file list" } else { "Esc: back to the list" };
        (["h/?: help"].into_iter())
            .chain(own.iter().filter(|(_, shown)| *shown).map(|(hint, _)| *hint))
            .chain(["Tab: next pane", back, "q: quit"])
            .map(String::from)
            .collect()
    }

    /// Key hints of a view, most used first: on a narrow terminal the
    /// first page is what is seen without paging. They are the hints of
    /// the pane that has the keys.
    fn view_hints(&self, view: usize) -> Vec<String> {
        let pane = self.hint_pane(view);
        if let Some(compare) = &self.compare {
            return match pane {
                HintPane::Commits => compare.hints(),
                // 0: of no view, so without the keys of one.
                _ => self.pane_hints(0, pane),
            };
        }
        if pane != HintPane::List {
            return self.pane_hints(view, pane);
        }
        let items: Vec<String> = match view {
            // Inside a merge the way out comes first: nothing else on the
            // screen says how to get back to the whole list.
            1 if !self.drill_stack.is_empty() => {
                let mut items = vec!["Esc/Backspace: back to all commits".to_string()];
                items.extend(self.commit_list_hints());
                items
            }
            1 => self.commit_list_hints(),
            2..=4 => {
                // Only the keys that act on the list on screen: a remote
                // branch is not renamed, deleted locally or pushed, and
                // only a local branch has an upstream.
                let (local, tags) = (view == 2, view == 4);
                [
                    ("h/?: help", true),
                    (self.compare_key_hint(), self.compare_mark.is_some()),
                    ("Enter: switch", true),
                    ("-: previous", true),
                    ("b: remote", view == 2),
                    ("b: local", view == 3),
                    ("/: filter", true),
                    ("M: merge / rebase\u{2026}", true),
                    ("c: cherry-pick", true),
                    ("B: new branch", true),
                    ("T: new tag", true),
                    ("|: mark to compare", self.compare_mark.is_none()),
                    ("R: rename", local || tags),
                    ("d: delete", local || tags),
                    ("U: undo", true),
                    ("f: fetch", true),
                    ("F: pull", true),
                    ("w: push", local || tags),
                    ("X: delete on remote", true),
                    ("^: upstream", local),
                    ("O: sort", true),
                    ("Space: pin / unpin", true),
                    ("v: commits", true),
                    ("Tab: list / commits / files / changes", true),
                    ("y: copy name", true),
                    ("r: reload", true),
                    ("Esc: back", true),
                ]
                .into_iter()
                .filter(|(_, acts)| *acts)
                .map(|(hint, _)| hint.to_string())
                .collect()
            }
            5 => {
                // Enter and Esc are named by what they do where the
                // cursor is: on the row of a folder, inside a folder.
                let staging = self.staging.as_ref();
                let inside = staging.is_some_and(|staging| staging.folder().is_some());
                let on_folder = staging.and_then(|staging| staging.selected_file()).is_some_and(|file| {
                    file.stage_state == crate::git::StageState::UntrackedDir
                });
                let in_conflict = staging.and_then(|staging| staging.selected_file()).is_some_and(|file| file.in_conflict());
                let folds = self.folds_untracked();
                [
                    // Inside a folder the way out comes first, as inside
                    // a merge of the commit list.
                    ("Esc/Backspace: up one folder", inside),
                    ("h/?: help", true),
                    ("Enter: resolve conflict", in_conflict),
                    ("Space: toggle", !in_conflict),
                    ("Space: mark resolved", in_conflict),
                    ("Enter: open folder", on_folder),
                    ("Enter: commit", !on_folder && !in_conflict),
                    ("m: into the last commit", self.head_hash.is_some()),
                    ("c: new commit", true),
                    ("a: stage all", !inside),
                    ("A: unstage all", !inside),
                    ("a: stage all in folder", inside),
                    ("A: unstage all in folder", inside),
                    ("x: discard file", true),
                    ("X: discard all", true),
                    ("d: delete untracked", true),
                    ("D: delete all untracked", true),
                    ("W: stash", true),
                    ("/: find a file", true),
                    (".: menu of the file", true),
                    ("\\: untracked as folders", !folds),
                    ("\\: untracked as files", folds),
                    ("Tab: file list / diff", true),
                    ("-: previous branch", true),
                    ("r: reload", true),
                    ("Esc: back", !inside),
                ]
                .into_iter()
                .filter(|(_, shown)| *shown)
                .map(|(hint, _)| hint.to_string())
                .collect()
            }
            8 => [
                "h/?: help",
                "Space/Enter: change",
                "+/-: next / previous value",
                "d: default",
                "R: all defaults",
                "Tab: list / button",
                "/: filter",
                "v: about",
                "r: read files again",
                "Esc: back",
            ]
            .map(String::from)
            .to_vec(),
            9 => [
                "h/?: help",
                "Enter: open",
                "A: add",
                "x: take off the list",
                "/: filter",
                ".: menu",
                "y: copy name",
                "v: commits",
                "Tab: list / commits / files / changes",
                "r: read again",
                "Esc: back",
            ]
            .map(String::from)
            .to_vec(),
            10 => [
                "h/?: help",
                "Enter: files",
                "B: new branch",
                "T: new tag",
                "c: cherry-pick",
                ".: menu",
                "O: only lost",
                "d: entry / commit changes",
                "v: changes",
                "N: next ref",
                "/: filter",
                "y: copy hash",
                "Tab: list / files / changes",
                "U: undo",
                "r: read again",
                "Esc: back",
            ]
            .map(String::from)
            .to_vec(),
            7 => [
                "h/?: help",
                "Enter: undo the selected change",
                "U: undo the newest",
                "x: forget",
                "X: forget all",
                "v: changes",
                "Tab: list / files / changes",
                "-: previous branch",
                "r: check again",
                "Esc: back",
            ]
            .map(String::from)
            .to_vec(),
            _ => [
                "h/?: help",
                "a: apply",
                "p: pop",
                "d: drop",
                "W: new stash",
                "Tab: list / files / changes",
                "-: previous branch",
                "r: reload",
                "Esc: back",
            ]
            .map(String::from)
            .to_vec(),
        };
        items
    }

    /// The first screen row for a terminal `width` columns wide.
    pub(crate) fn title_layout(&self, width: u16) -> crate::app::layout::TitleLayout {
        let view = self.base_view();
        // The page belongs to the pane it was paged in: another pane has
        // other hints and starts on its first page. (`follow_hints_pane`
        // forgets the page after the key; this is the frame in between
        // and a focus that moved without a key.)
        let same_pane = self.hints_pane == (view, self.hint_pane(view));
        let page = if same_pane { self.hints_page } else { 0 };
        let mut layout =
            crate::app::layout::title_layout(strip_item(view), &self.strip_views(), &self.view_hints(view), width, page);
        layout.no_repository = self.no_repository;
        layout
    }

    /// ghh was started in a folder that is no repository: it opens in
    /// Repositories, where one can be chosen, and says why.
    pub(crate) fn start_without_repository(&mut self) {
        self.no_repository = true;
        self.enter_repos();
        let next = match self.status_message.take() {
            Some(said) => said,
            None => "Enter opens one of the list, A adds one by its path.".into(),
        };
        self.status_message = Some(format!("Not a git repository: {}. {next}", self.repo_name));
    }

    /// The view `Esc` goes back to from the others: the commit list, or
    /// Repositories when there is no repository.
    pub(crate) fn home_view(&self) -> usize {
        if self.no_repository { 9 } else { 1 }
    }

    /// True, and said on the status line, when no repository is open: the
    /// caller then does nothing.
    fn refused_without_repository(&mut self) -> bool {
        if self.no_repository {
            self.status_message = Some(match self.current_view() {
                Some(9) => "Not a git repository: open one from this list first.".into(),
                _ => "Not a git repository: open one in Repos (i) first.".into(),
            });
        }
        self.no_repository
    }

    /// The views the strip names, in its order. Options, Undo and Reflog can be
    /// left out by the settings (`menu`); the one that is open is always
    /// named, else nothing on screen would say where one is.
    pub(crate) fn strip_views(&self) -> Vec<usize> {
        let menu = self.settings.resolved.menu.unwrap_or_default();
        let open = self.base_view();
        (STRIP_ORDER.into_iter())
            .filter(|view| match view {
                7 => menu.undo || open == 7,
                8 => menu.options || open == 8,
                10 => menu.reflog || open == 10,
                _ => true,
            })
            .collect()
    }

    /// After every key and click: the keys went to another pane, so the
    /// page its hints were on is forgotten. Coming back starts on the
    /// first page too.
    pub(crate) fn follow_hints_pane(&mut self) {
        let view = self.base_view();
        let pane = (view, self.hint_pane(view));
        if self.hints_pane != pane {
            (self.hints_pane, self.hints_page) = (pane, 0);
        }
    }

    /// `>` / `<`, or a click on `…›` / `‹…`: the next or previous page of
    /// key hints, when the terminal is too narrow for all of them.
    pub(crate) fn page_hints(&mut self, forward: bool) {
        let width = Self::screen_area().map_or(u16::MAX, |area| area.width);
        self.page_hints_in(width, forward);
    }

    /// `page_hints` for a terminal `width` columns wide. Stops at the first
    /// and at the last page.
    pub(crate) fn page_hints_in(&mut self, width: u16, forward: bool) {
        let layout = self.title_layout(width);
        self.hints_page = if forward {
            (layout.page + 1).min(layout.pages - 1)
        } else {
            layout.page.saturating_sub(1)
        };
        let view = self.base_view();
        self.hints_pane = (view, self.hint_pane(view));
    }

    /// A left click on the first screen row: a view, or a hints pager.
    /// Returns whether the click was on one of them.
    pub(crate) fn click_title(&mut self, column: u16, width: u16) -> bool {
        let layout = self.title_layout(width);
        let within = |zone: Option<(u16, u16)>| zone.is_some_and(|(a, b)| (a..b).contains(&column));
        // The program name, first on the line: the About popup.
        if within(Some(layout.name)) {
            self.show_about = true;
            return true;
        }
        let hit = if within(layout.prev) {
            TitleHit::PreviousHints
        } else if within(layout.next) {
            TitleHit::NextHints
        } else if let Some(index) = layout
            .strip
            .iter()
            .position(|(_, start, end)| (*start..*end).contains(&column))
        {
            TitleHit::View(layout.views[index])
        } else {
            return false;
        };
        match hit {
            // "2 Branches" is clicked as its key is pressed.
            TitleHit::View(2) => self.switch_view_to(self.branches_view()),
            TitleHit::View(view) => self.switch_view_to(view),
            TitleHit::PreviousHints => self.page_hints_in(width, false),
            TitleHit::NextHints => self.page_hints_in(width, true),
        }
        true
    }

    /// Number of the view on screen (1-10); `None` in a mode that is not
    /// one of them (a popup, an editor, squash, move).
    pub fn current_view(&self) -> Option<usize> {
        match self.mode() {
            Mode::Normal => Some(1),
            Mode::Refs => self.refs.as_ref().map(|refs| match refs.group {
                RefGroup::Local => 2,
                RefGroup::Remote => 3,
                RefGroup::Tag => 4,
            }),
            Mode::Staging => Some(5),
            Mode::Stash => Some(6),
            Mode::UndoList => Some(7),
            Mode::Options => Some(8),
            Mode::Repos => Some(9),
            Mode::Reflog => Some(10),
            // It lies over the view it was opened from.
            Mode::Compare => Some(self.base_view()),
            _ => None,
        }
    }

    /// The keys that mean the same in every numbered view. Each view hands
    /// its key here first and goes on to its own keys only on `false`, so a
    /// key added here works in all of them. Not called where keys are text
    /// (a filter being typed) or in a sub-mode (squash, move, a popup).
    pub(crate) fn handle_view_key(&mut self, key: KeyEvent) -> bool {
        // Ctrl / Alt chords belong to the view (Ctrl+U, Ctrl+F: scrolling).
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return false;
        }
        match key.code {
            // Before the keys of the strip: `i`, `u` and `o` are among those too.
            KeyCode::Char(letter @ ('b' | 't' | 's' | 'S' | 'u' | 'o' | 'i')) => {
                self.switch_view_by_letter(letter)
            }
            KeyCode::Char(digit) if view_of_key(digit).is_some() => self.switch_view(digit),
            KeyCode::Right => self.step_view(true),
            KeyCode::Left => self.step_view(false),
            KeyCode::Char('>') => self.page_hints(true),
            KeyCode::Char('<') => self.page_hints(false),
            // What acts on the repository; the views are refused in `switch_view_to`.
            KeyCode::Char('U' | 'f' | 'F' | '-') if self.refused_without_repository() => {}
            KeyCode::Char('U') => self.request_undo(),
            KeyCode::Char('f') => self.fetch_remotes(),
            KeyCode::Char('F') => self.pull(),
            // Only while a cherry-pick or a revert is unfinished: `c` is a key of
            // its own in the views (staging: commit).
            KeyCode::Char('c') if self.pick_state.is_some() => self.resume_pick(),
            KeyCode::Char('-') => self.switch_to_previous_branch(),
            _ => return false,
        }
        true
    }

    /// The letter shortcuts of the views, the same from every one of them:
    /// `b` branches, `t` tags, `s` staging, `S` stashes, `u` undo,
    /// `o` options, `i` repositories.
    pub(crate) fn switch_view_by_letter(&mut self, letter: char) {
        let (target, name) = match letter {
            'b' => (self.branches_view(), "commit_list.action.enter_refs"),
            't' => (4, "commit_list.action.enter_refs"),
            's' => (5, "commit_list.action.enter_staging"),
            'S' => (6, "commit_list.action.enter_stash"),
            'u' => (7, "commit_list.action.enter_undo"),
            'o' => (8, "commit_list.action.enter_options"),
            'i' => (9, "commit_list.action.enter_repos"),
            _ => return,
        };
        // Timed only from the commit list: the perf names are its actions.
        if matches!(self.mode(), Mode::Normal) {
            self.mark_perf_action(name);
        }
        self.switch_view_to(target);
    }

    /// `→` / `←`: the next or the previous view, around both ends.
    pub(crate) fn step_view(&mut self, forward: bool) {
        let Some(current) = self.current_view() else {
            return;
        };
        // The strip as it is drawn: a view left out of it is stepped over.
        // Branches is two steps, Local then Remote.
        let strip: Vec<usize> = (self.strip_views().into_iter())
            .filter(|view| !self.no_repository || opens_anywhere(*view))
            .flat_map(|view| if view == 2 { vec![2, 3] } else { vec![view] })
            .collect();
        let Some(at) = strip.iter().position(|view| *view == current) else {
            return;
        };
        let step = if forward { 1 } else { strip.len() - 1 };
        self.switch_view_to(strip[(at + step) % strip.len()]);
    }

    /// A digit key in one of the views. Callers hand it over only where a
    /// digit is a key, not text.
    pub(crate) fn switch_view(&mut self, digit: char) {
        match view_of_key(digit) {
            Some(2) => self.switch_view_to(self.branches_view()),
            Some(target) => self.switch_view_to(target),
            None => {}
        }
    }

    /// The view (2 Local or 3 Remote) the key of Branches goes to: Local,
    /// and from Local the other one. From elsewhere Remote too when a
    /// comparison waits there.
    pub(crate) fn branches_view(&self) -> usize {
        match (self.current_view(), &self.compare_kept) {
            (Some(2), _) => 3,
            (Some(3), _) => 2,
            (_, Some((3, _))) => 3,
            _ => 2,
        }
    }

    /// Go to view `target` (1-10): by digit, letter, arrow or a click on the
    /// strip. The view that is open is left the way its `Esc` leaves it.
    /// Nothing happens in a mode that is not a view, or when the target
    /// refuses to open (staging while the history still loads). With a
    /// comparison that lies over the target, that is what is shown.
    pub(crate) fn switch_view_to(&mut self, target: usize) {
        if matches!(self.mode(), Mode::Compare) && self.current_view() == Some(target) {
            return;
        }
        self.switch_to_bare_view(target);
        self.resume_compare();
    }

    /// The same for a jump to something in view `target` itself: a
    /// comparison over it stays out of the way until the view is asked for
    /// by its key.
    pub(crate) fn switch_to_bare_view(&mut self, target: usize) {
        let Some(current) = self.current_view() else {
            return;
        };
        if !(1..=VIEWS.len()).contains(&target) {
            return;
        }
        // Before anything is closed: the view on screen stays.
        if !opens_anywhere(target) && self.refused_without_repository() {
            return;
        }
        // The view under it can be the one wanted.
        self.keep_compare();
        if target == current {
            return;
        }
        let group = match target {
            2 => Some(RefGroup::Local),
            3 => Some(RefGroup::Remote),
            4 => Some(RefGroup::Tag),
            _ => None,
        };
        // Another view, another set of hints: back to their first page.
        self.hints_page = 0;
        // A selection is cells of the screen the view leaves.
        self.clear_text_selection();
        // Between the three lists of the Refs screen nothing is left.
        if group.is_some() && self.refs.is_some() {
            self.remember_refs();
        }
        // The Refs screen is open and stays: it only shows another list,
        // with the cursor on the name that list had last.
        if let (Some(group), Some(refs)) = (group, self.refs.as_mut()) {
            refs.set_group(group);
            let named = self.refs_memo.clone();
            let name = match group {
                RefGroup::Local => named.local,
                RefGroup::Remote => named.remote,
                RefGroup::Tag => named.tags,
            };
            refs.select_named(name.as_deref());
            self.sync_refs_side();
            return;
        }
        // Staging opens while the history is still being read too: only a
        // commit waits for it (`commit_waits_for_history`).
        match self.mode() {
            Mode::Refs => {
                self.remember_refs();
                self.refs = None;
                self.nav.pop();
            }
            Mode::Staging => {
                self.keep_commit_draft();
                self.staging = None;
                self.nav.pop();
                self.refresh_working_tree();
            }
            Mode::Stash => {
                self.stash = None;
                self.nav.pop();
                self.refresh_working_tree();
            }
            Mode::UndoList => {
                self.undo_view = None;
                self.nav.pop();
            }
            Mode::Options => {
                self.options = None;
                self.nav.pop();
            }
            Mode::Repos => {
                self.repos = None;
                self.nav.pop();
            }
            Mode::Reflog => {
                self.reflog = None;
                self.nav.pop();
            }
            _ => {}
        }
        self.status_message = None;
        match (target, group) {
            (_, Some(group)) => self.enter_refs(group),
            (5, _) => self.enter_staging(),
            (6, _) => self.enter_stash(),
            (7, _) => self.enter_undo_view(),
            (8, _) => self.enter_options(),
            (9, _) => self.enter_repos(),
            (10, _) => self.enter_reflog(),
            _ => {} // 1: the commit list is what is left
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::refs::testing::{repo, run};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn press(app: &mut App, c: char) {
        app.process_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }

    /// Undo and Options have a letter and no digit: `u` and `o`, the last
    /// two of the strip. `7` … `0` are keys of no view.
    #[test]
    fn undo_and_options_are_on_letters_and_last_in_the_strip() {
        let (mut app, dir) = app("views-zero");
        for from in ['1', '2', '4', '5'] {
            press(&mut app, from);
            press(&mut app, 'o');
            assert_eq!(app.current_view(), Some(8), "o in view {from}");
            press(&mut app, 'u');
            assert_eq!(app.current_view(), Some(7), "u in view {from}");
        }
        for (key, view) in [('6', 10), ('i', 9)] {
            press(&mut app, key);
            assert_eq!(app.current_view(), Some(view), "{key}");
        }
        press(&mut app, '1');
        for key in ['7', '8', '9', '0'] {
            press(&mut app, key);
            assert_eq!(app.current_view(), Some(1), "{key} is the key of no view");
        }
        let labels: Vec<String> = app.title_layout(200).strip.into_iter().map(|(label, ..)| label).collect();
        assert_eq!(labels[5..], ["6 Reflog", "i Repos", "u Undo", "o Options"]);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// `menu.options` / `menu.undo` off: the view is not in the strip and
    /// the arrows step over it; its keys open it, and then it is named.
    #[test]
    fn views_left_out_of_the_strip_keep_their_keys() {
        let (mut app, dir) = app("views-menu");
        app.settings.resolved.menu = Some(crate::settings::Menu {
            options: false,
            undo: false,
            reflog: false,
        });
        let labels = |app: &App| -> Vec<String> {
            (app.title_layout(200).strip.into_iter())
                .map(|(label, ..)| label)
                .collect()
        };
        assert_eq!(
            labels(&app),
            ["1 List", "2 Branches", "3 Tags", "4 Staging", "5 Stashes", "i Repos"]
        );
        press(&mut app, 'i');
        app.process_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(app.current_view(), Some(1), "right from the last one named");
        app.process_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        assert_eq!(app.current_view(), Some(9));
        // Each is the last one named while the other is left out.
        for (key, view, label, right) in
            [('o', 8, "o Options", 1), ('u', 7, "u Undo", 1)]
        {
            press(&mut app, '1');
            press(&mut app, key);
            assert_eq!(app.current_view(), Some(view), "{key}");
            assert!(labels(&app).iter().any(|named| named == label), "{label} is named while open");
            // A click on its item is a click on this view.
            let layout = app.title_layout(200);
            let at = layout.strip.iter().position(|(named, ..)| named == label).unwrap();
            assert_eq!(layout.views[at], view);
            // The arrows leave it for its neighbours in the strip.
            app.process_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
            assert_eq!(app.current_view(), Some(right), "right from {label}");
        }
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Every view from every other one, by its key. `2` in Branches is
    /// the other half of it.
    #[test]
    fn digits_switch_between_all_views() {
        let dir = repo("views");
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        assert_eq!(app.current_view(), Some(1));
        for from in VIEW_KEYS {
            for to in VIEW_KEYS {
                // From the list: `2` pressed in Branches is not Local.
                press(&mut app, '1');
                press(&mut app, from);
                assert_eq!(app.current_view(), view_of_key(from));
                press(&mut app, to);
                let there = if (from, to) == ('2', '2') { Some(3) } else { view_of_key(to) };
                assert_eq!(app.current_view(), there, "{from} -> {to}");
                // One screen on top of the list at most; nothing piles up.
                assert!(app.nav.depth() <= 2, "{from} -> {to}");
                let open = [
                    app.refs.is_some(),
                    app.staging.is_some(),
                    app.stash.is_some(),
                ];
                assert!(
                    open.iter().filter(|open| **open).count() <= 1,
                    "the view left is closed ({from} -> {to})"
                );
            }
        }
        press(&mut app, '1');
        assert!(matches!(app.mode(), Mode::Normal));
        assert!(app.refs.is_none() && app.staging.is_none() && app.stash.is_none());
        assert!(app.undo_view.is_none());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    fn arrow(app: &mut App, code: KeyCode) {
        app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    /// Arrows walk all ten views in strip order and wrap at both ends;
    /// under a popup they belong to the popup; a view that refuses to open
    /// (staging while the history loads) leaves the open one in place.
    #[test]
    fn arrows_walk_the_views_around_both_ends() {
        let dir = repo("views-arrows");
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        let mut seen = Vec::new();
        for _ in 0..11 {
            seen.push(app.current_view().unwrap());
            arrow(&mut app, KeyCode::Right);
        }
        // As in the strip: Reflog and Repositories (views 10 and 9
        // inside), then Undo (7), Options (8) last.
        assert_eq!(
            seen,
            [1, 2, 3, 4, 5, 6, 10, 9, 7, 8, 1],
            "right, wrapping to the list"
        );
        arrow(&mut app, KeyCode::Left);
        assert_eq!(app.current_view(), Some(1));
        arrow(&mut app, KeyCode::Left);
        assert_eq!(app.current_view(), Some(8), "left from the list wraps: Options");
        arrow(&mut app, KeyCode::Left);
        assert_eq!(app.current_view(), Some(7), "Undo stands before Options");
        arrow(&mut app, KeyCode::Left);
        assert_eq!(app.current_view(), Some(9), "Repositories stands before Undo");
        arrow(&mut app, KeyCode::Left);
        assert_eq!(app.current_view(), Some(10), "Reflog before Repositories");
        arrow(&mut app, KeyCode::Left);
        assert_eq!(app.current_view(), Some(6), "Stashes before Reflog");
        arrow(&mut app, KeyCode::Left);
        assert_eq!(app.current_view(), Some(5));
        arrow(&mut app, KeyCode::Left);
        assert_eq!(app.current_view(), Some(4));

        // Under a popup the arrows belong to the popup.
        arrow(&mut app, KeyCode::Char('T'));
        assert!(matches!(app.mode(), Mode::RefChoice));
        arrow(&mut app, KeyCode::Right);
        assert!(matches!(app.mode(), Mode::RefChoice));
        arrow(&mut app, KeyCode::Esc);

        // While history loads the arrows still go round every view:
        // staging opens (only a commit waits), and the stashes after it.
        app.history_loading = true;
        arrow(&mut app, KeyCode::Right);
        assert_eq!(app.current_view(), Some(5));
        arrow(&mut app, KeyCode::Right);
        assert_eq!(app.current_view(), Some(6));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Every view has its own status line: what the commit list says is
    /// there again after a look at another view, and so is what that
    /// view said. A view that says something on the way in is believed.
    #[test]
    fn each_view_keeps_its_own_status_line() {
        let (mut app, dir) = app("views-status-own");
        let said = |app: &App| app.status_message.clone().unwrap_or_default();
        // Said in the background, before any key was pressed: the first
        // key already leaves the list, and the line must not be lost.
        app.status_message = Some("Full history loaded in 0.10s: 3 commits.".into());

        // Stashes says its own on the way in; the list's line waits.
        press(&mut app, '5');
        assert_eq!(said(&app), "No stashes.");
        // Back by Esc, by the digit, by an arrow: the list's line is back.
        app.process_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.current_view(), Some(1));
        assert_eq!(said(&app), "Full history loaded in 0.10s: 3 commits.");
        press(&mut app, '5');
        press(&mut app, '1');
        assert_eq!(said(&app), "Full history loaded in 0.10s: 3 commits.");

        // Round all the views by arrow: each arrives with what it has to
        // say, and the list has its line at the end.
        app.view_status[2] = None;
        for _ in 0..10 {
            arrow(&mut app, KeyCode::Right);
        }
        assert_eq!(app.current_view(), Some(1));
        assert_eq!(said(&app), "Full history loaded in 0.10s: 3 commits.");

        // A view's own line comes back too: Options, after a change
        // (said after the last key there, as a background result is).
        press(&mut app, 'o');
        app.status_message = Some("Ask before quitting: yes.".into());
        press(&mut app, '1');
        assert_eq!(said(&app), "Full history loaded in 0.10s: 3 commits.");
        press(&mut app, 'o');
        assert_eq!(said(&app), "Ask before quitting: yes.");

        // A popup in between loses nothing: help over the list.
        press(&mut app, '1');
        press(&mut app, '?');
        app.process_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(said(&app), "Full history loaded in 0.10s: 3 commits.");
        // A click on the first line changes the view like a key.
        crate::app::layout::TEST_SCREEN
            .with(|area| area.set(Some(ratatui::layout::Rect::new(0, 0, 160, 30))));
        let strip = app.title_layout(160).strip;
        let (_, start, _) = strip.iter().find(|(text, ..)| text.contains("Stashes")).unwrap().clone();
        app.handle_mouse(crossterm::event::MouseEvent {
            kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
            column: start + 1,
            row: 0,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!((app.current_view(), said(&app).as_str()), (Some(6), "No stashes."));
        press(&mut app, '1');
        assert_eq!(said(&app), "Full history loaded in 0.10s: 3 commits.");
        crate::app::layout::TEST_SCREEN.with(|area| area.set(None));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The history finishes loading while another view is on screen (a
    /// start in the stash view): what the load says is the commit list's.
    /// It is not shown over the stashes, and it is there in the list.
    #[test]
    fn what_the_load_says_waits_for_the_commit_list() {
        let (mut app, dir) = app("views-status-load");
        press(&mut app, '5');
        assert_eq!(app.status_message.as_deref(), Some("No stashes."));
        // The background step of a turn of the loop, as the load ends.
        let before = app.status_message.clone();
        app.status_message = Some("Session restored. Full history loaded in 9.21s: 3 commits.".into());
        app.keep_list_status_for_the_list(app.current_view(), before);
        assert_eq!(app.status_message.as_deref(), Some("No stashes."), "the stashes keep their line");
        press(&mut app, '1');
        assert_eq!(
            app.status_message.as_deref(),
            Some("Session restored. Full history loaded in 9.21s: 3 commits.")
        );
        // The step itself went to another view (it was the list's turn
        // when it began): the list's older line is not shown in the view
        // arrived in, and what the step said is the list's.
        press(&mut app, '1');
        app.status_message = Some("Loaded 500 commits, loading more...".into());
        let (view_before, before) = (app.current_view(), app.status_message.clone());
        app.switch_view_to(5);
        app.status_message = Some("Session restored. Full history loaded in 9.21s: 3 commits.".into());
        app.keep_list_status_for_the_list(view_before, before);
        assert_eq!(app.current_view(), Some(5));
        assert_eq!(app.status_message, None, "nothing of the list in staging");
        press(&mut app, '1');
        assert_eq!(
            app.status_message.as_deref(),
            Some("Session restored. Full history loaded in 9.21s: 3 commits.")
        );
        // In the commit list itself the load speaks at once.
        let before = app.status_message.clone();
        app.status_message = Some("Full history loaded in 0.20s: 3 commits.".into());
        app.keep_list_status_for_the_list(app.current_view(), before);
        assert_eq!(app.status_message.as_deref(), Some("Full history loaded in 0.20s: 3 commits."));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The app on a fresh test repository, its history taken as loaded.
    fn app(name: &str) -> (App, std::path::PathBuf) {
        let dir = repo(name);
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        (app, dir)
    }

    /// The row of text a title layout draws.
    fn drawn(app: &App, width: u16) -> String {
        let line = crate::ui::helpers::view_title(&app.title_layout(width), app.base_view());
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    /// What is drawn sits exactly where the layout says a click hits.
    #[test]
    fn title_is_drawn_on_its_click_zones() {
        let (mut app, dir) = app("views-zones");
        for width in [240u16, 160, 120, 99, 80, 60] {
            for page in 0..6 {
                app.hints_page = page;
                let layout = app.title_layout(width);
                let text: Vec<char> = drawn(&app, width).chars().collect();
                let at = |start: u16, len: usize| -> String {
                    text.iter().skip(usize::from(start)).take(len).collect()
                };
                for (label, start, end) in &layout.strip {
                    assert_eq!(&at(*start, label.chars().count()), label, "width {width}");
                    assert_eq!(usize::from(end - start), label.chars().count());
                }
                for (hint, start) in &layout.hints {
                    assert_eq!(&at(*start, hint.chars().count()), hint, "width {width}");
                }
                let (prev_mark, next_mark) = crate::app::layout::pager_marks();
                if let Some((start, _)) = layout.prev {
                    assert_eq!(at(start, 2), prev_mark);
                }
                if let Some((start, _)) = layout.next {
                    assert_eq!(at(start, 2), next_mark);
                }
            }
        }
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Hints are whole items; what does not fit is on a later page, and
    /// paging forward shows every hint exactly once at any width.
    #[test]
    fn hints_page_instead_of_being_cut() {
        let (mut app, dir) = app("views-pages");
        let all = app.view_hints(1);
        assert_eq!(all[0], "h/?: help", "help first: always on page one");

        // Wide enough: one page, no pagers, full strip.
        let wide = app.title_layout(400);
        assert_eq!((wide.pages, wide.prev, wide.next), (1, None, None));
        assert_eq!(wide.hints.len(), all.len());
        assert_eq!(wide.strip[1].0, "2 Branches");

        for width in [160u16, 120, 99, 80, 60] {
            app.hints_page = 0;
            let mut seen = Vec::new();
            loop {
                let layout = app.title_layout(width);
                assert!(!layout.hints.is_empty(), "a page is never empty");
                let end = match layout.next {
                    Some((_, end)) => end,
                    None => layout
                        .hints
                        .last()
                        .map_or(0, |(hint, start)| start + hint.chars().count() as u16),
                };
                // One hint wider than the room is the only thing allowed over.
                assert!(
                    end <= width || layout.hints.len() == 1,
                    "width {width}, page {}: ends at {end}",
                    layout.page
                );
                assert_eq!(layout.prev.is_some(), layout.page > 0);
                assert_eq!(layout.next.is_some(), layout.page + 1 < layout.pages);
                seen.extend(layout.hints.iter().map(|(hint, _)| hint.clone()));
                if layout.next.is_none() {
                    break;
                }
                app.page_hints_in(width, true);
            }
            assert_eq!(seen, all, "width {width}: every hint, once, in order");
            assert!(app.hints_page > 0, "width {width} needs paging");
            // Past the last page stays on the last; back ends on the first.
            let last = app.hints_page;
            app.page_hints_in(width, true);
            assert_eq!(app.hints_page, last);
            for _ in 0..last {
                app.page_hints_in(width, false);
            }
            assert_eq!(app.hints_page, 0);
            app.page_hints_in(width, false);
            assert_eq!(app.hints_page, 0);
        }

        // Narrow: every item of the strip stays, only the current one is named.
        let narrow = app.title_layout(80);
        let labels: Vec<&str> = narrow
            .strip
            .iter()
            .map(|(label, ..)| label.as_str())
            .collect();
        assert_eq!(labels, ["1 List", "2", "3", "4", "5", "6", "i", "u", "o"]);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The first line names only keys that act on the list on screen.
    #[test]
    fn branch_hints_follow_the_list_on_screen() {
        let (app, dir) = app("views-ref-hints");
        let has = |view: usize, hint: &str| app.view_hints(view).iter().any(|item| item == hint);
        for (hint, local, remote, tags) in [
            ("w: push", true, false, true),
            ("R: rename", true, false, true),
            ("d: delete", true, false, true),
            ("^: upstream", true, false, false),
            ("f: fetch", true, true, true),
            ("M: merge / rebase\u{2026}", true, true, true),
            ("X: delete on remote", true, true, true),
            ("Enter: switch", true, true, true),
        ] {
            assert_eq!(
                (has(2, hint), has(3, hint), has(4, hint)),
                (local, remote, tags),
                "{hint}"
            );
        }
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The first line names the keys of the pane that has them, in every
    /// view; a pane that is not shown has none, the list's stay.
    #[test]
    fn hints_follow_the_pane_that_has_the_keys() {
        let (mut app, dir) = app("views-pane-hints");
        let hints = |app: &App| app.view_hints(app.base_view());
        let has = |app: &App, hint: &str| hints(app).iter().any(|item| item == hint);
        // Whatever pane: the help first, the ways out last.
        let framed = |app: &App| {
            let hints = hints(app);
            assert_eq!(hints[0], "h/?: help");
            assert_eq!(hints.last().map(String::as_str), Some("q: quit"));
            assert!(hints[hints.len() - 2].starts_with("Esc: back to the "), "{hints:?}");
            assert!(hints[hints.len() - 3].starts_with("Tab: "), "{hints:?}");
        };

        // Commit list. Without the diff there is no pane to go to.
        app.show_commit_diff = false;
        assert!(has(&app, "e: edit"));
        assert_eq!(has(&app, "Tab: next pane"), app.working_tree_selected());
        app.commit_list_focus = CommitListFocus::Diff;
        assert!(has(&app, "e: edit"), "the diff is hidden: the keys are the list's");
        app.show_commit_diff = true;
        framed(&app);
        assert!(!has(&app, "e: edit") && !has(&app, "D: delete commit"));
        assert!(has(&app, "/: find in the diff") && has(&app, ":: go to line"));
        // `n` and `z` only with a search that is kept.
        assert!(!has(&app, "n/N: next / previous match"));
        app.diff_look.find.text = "x".into();
        assert!(has(&app, "n/N: next / previous match") && has(&app, "Z: drop the search"));
        app.commit_list_focus = CommitListFocus::Files;
        framed(&app);
        assert!(has(&app, "/: find a file") && !has(&app, "/: find in the diff"));
        app.commit_list_focus = CommitListFocus::DiffInfo;
        assert!(has(&app, ".: copy menu"));
        // Details has the keys only on the row of the uncommitted changes.
        app.commit_list_focus = CommitListFocus::Details;
        assert_eq!(app.hint_pane(1) == HintPane::Details, app.working_tree_selected());
        app.commit_list_focus = CommitListFocus::List;
        assert!(has(&app, "e: edit") && has(&app, "Tab: next pane"));

        // Branches: the commits pane.
        press(&mut app, '2');
        assert!(has(&app, "Enter: switch"));
        let refs = app.refs.as_mut().unwrap();
        (refs.side.hidden, refs.side.focus) = (false, RefsFocus::Commits);
        framed(&app);
        assert!(has(&app, "/: filter commits") && !has(&app, "Enter: switch"));
        app.refs.as_mut().unwrap().side.hidden = true;
        assert!(has(&app, "Enter: switch"), "hidden panes: the list's keys");

        // Staging: the diff.
        press(&mut app, '4');
        assert!(has(&app, "Space: toggle") && has(&app, "/: find a file"));
        app.staging.as_mut().unwrap().focus = StagingFocus::Diff;
        framed(&app);
        assert!(!has(&app, "Space: toggle") && has(&app, "Esc: back to the file list"));

        // Stashes and Undo: files and changes.
        press(&mut app, '5');
        assert!(has(&app, "d: drop"));
        app.stash.as_mut().unwrap().focus = SideFocus::Changes;
        framed(&app);
        assert!(!has(&app, "d: drop") && has(&app, "~: wrap lines"));
        press(&mut app, 'u');
        assert!(has(&app, "x: forget"));
        let undo = app.undo_view.as_mut().unwrap();
        (undo.hide_changes, undo.focus) = (false, SideFocus::Files);
        framed(&app);
        assert!(!has(&app, "x: forget") && has(&app, "j/k: pick a file"));

        // Options: the button under the list.
        press(&mut app, 'o');
        assert!(has(&app, "d: default"));
        app.options.as_mut().unwrap().button_focused = true;
        framed(&app);
        assert!(has(&app, "Enter/Space: restore default settings") && !has(&app, "d: default"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The page of hints is the pane's it was paged in: another pane
    /// shows its first page.
    #[test]
    fn another_pane_starts_on_its_first_page_of_hints() {
        let (mut app, dir) = app("views-pane-page");
        app.show_commit_diff = true;
        app.page_hints_in(80, true);
        assert_eq!(app.title_layout(80).page, 1);
        app.commit_list_focus = CommitListFocus::Diff;
        let diff = app.title_layout(80);
        assert_eq!(diff.page, 0);
        assert_eq!(diff.hints[0].0, "h/?: help");
        // Paged there, it is the diff's page; the list starts over.
        app.page_hints_in(80, true);
        assert_eq!(app.title_layout(80).page, 1);
        app.commit_list_focus = CommitListFocus::List;
        assert_eq!(app.title_layout(80).page, 0);
        // Through the keys the page is forgotten: back in the diff it
        // is the first one again.
        app.commit_list_focus = CommitListFocus::Diff;
        app.page_hints_in(80, true);
        app.process_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.hint_pane(1), HintPane::List);
        app.process_key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::NONE));
        assert_ne!(app.hint_pane(1), HintPane::List);
        assert_eq!((app.title_layout(80).page, app.hints_page), (0, 0));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A click on a view goes there, a click on a pager pages the hints,
    /// a click beside them or under a popup does nothing; a new view
    /// starts on its first page of hints.
    #[test]
    fn clicking_the_title_switches_views_and_pages_hints() {
        let (mut app, dir) = app("views-click");
        for width in [240u16, 80] {
            for view in [6, 2, 7, 8, 5, 4, 1] {
                let item = STRIP_ORDER.iter().position(|v| *v == view).unwrap();
                let start = app.title_layout(width).strip[item].1;
                assert!(app.click_title(start, width));
                assert_eq!(app.base_view(), view, "first column, width {width}");
                // Now it is the current view: its item may be wider.
                let end = app.title_layout(width).strip[item].2;
                assert!(app.click_title(end - 1, width));
                // Branches clicked while open: its other half, as its key.
                let again = if view == 2 { 3 } else { view };
                assert_eq!(app.base_view(), again, "last column, width {width}");
                if view == 2 {
                    assert!(app.click_title(start, width));
                    assert_eq!(app.base_view(), 2, "and back");
                }
            }
        }
        // The divider and a hint are not buttons.
        let layout = app.title_layout(120);
        assert!(!app.click_title(layout.divider, 120));
        assert!(!app.click_title(layout.hints[0].1, 120));
        assert_eq!(app.base_view(), 1);

        // Pagers.
        let next = layout.next.expect("120 columns need paging");
        assert!(app.click_title(next.0, 120));
        assert_eq!(app.hints_page, 1);
        let prev = app.title_layout(120).prev.expect("page 2 has a way back");
        assert!(app.click_title(prev.0, 120));
        assert_eq!(app.hints_page, 0);

        // Another view starts on its first page.
        app.page_hints_in(120, true);
        assert_eq!(app.hints_page, 1);
        press(&mut app, '4');
        assert_eq!(app.hints_page, 0);

        // Through the mouse router: row 0 only, never under a popup.
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        let click = |app: &mut App, column: u16, row: u16| {
            app.handle_mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column,
                row,
                modifiers: KeyModifiers::NONE,
            });
        };
        // The router lays the row out for the terminal it finds (crossterm
        // may report one even in a test run); use the same width here.
        let width = App::screen_area().map_or(u16::MAX, |area| area.width);
        let full = app.title_layout(width);
        click(&mut app, full.strip[2].1, 1);
        assert_eq!(app.base_view(), 5, "one row lower is not the title");
        click(&mut app, full.strip[2].1, 0);
        assert_eq!(app.base_view(), 4);
        arrow(&mut app, KeyCode::Char('T'));
        assert!(matches!(app.mode(), Mode::RefChoice));
        click(&mut app, full.strip[0].1, 0);
        assert!(
            matches!(app.mode(), Mode::RefChoice),
            "ignored under a popup"
        );
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// `-` goes back to the previous branch from every view, and the view
    /// stays; Ctrl chords are left to the view.
    #[test]
    fn minus_switches_to_the_previous_branch_from_every_view() {
        let (mut app, dir) = app("views-minus");
        let branch = |dir: &std::path::Path| crate::git::current_branch(dir);
        let mut expected = ["topic", "main"].into_iter().cycle();
        // Not Options: `-` is the previous value of a setting there.
        for view in VIEW_KEYS.into_iter().filter(|key| *key != 'o') {
            press(&mut app, '1');
            press(&mut app, view);
            press(&mut app, '-');
            assert_eq!(branch(&dir).as_deref(), expected.next(), "- in view {view}");
            assert_eq!(app.current_view(), view_of_key(view), "view {view} stays");
            // The history is read again after a switch; staging waits for it.
            app.initial_history_loader_rx = None;
            app.history_loading = false;
        }
        // Ctrl+U is not `U`: no undo question.
        press(&mut app, '1');
        assert!(!app.handle_view_key(KeyEvent::new(
            KeyCode::Char('U'),
            KeyModifiers::CONTROL
        )));
        // While the branches filter is typed, `-` is a letter.
        press(&mut app, '2');
        press(&mut app, '/');
        let before = branch(&dir);
        press(&mut app, '-');
        assert_eq!(app.refs.as_ref().unwrap().filter, "-");
        assert_eq!(branch(&dir), before);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// `b`, `t`, `s`, `S` go to their view from every view.
    #[test]
    fn letter_shortcuts_work_from_every_view() {
        let (mut app, dir) = app("views-letters");
        for from in VIEW_KEYS {
            for (letter, view) in [('b', 2), ('t', 4), ('s', 5), ('S', 6), ('u', 7), ('i', 9)] {
                press(&mut app, '1');
                press(&mut app, from);
                assert_eq!(app.current_view(), view_of_key(from));
                press(&mut app, letter);
                // `b` in Branches: its other half.
                let there = if (from, letter) == ('2', 'b') { 3 } else { view };
                assert_eq!(app.current_view(), Some(there), "{letter} from view {from}");
                assert!(app.nav.depth() <= 2);
            }
        }
        // In the branches filter they are letters.
        press(&mut app, '2');
        press(&mut app, '/');
        for letter in ['s', 'S', 'b', 't'] {
            press(&mut app, letter);
        }
        assert_eq!(app.current_view(), Some(2));
        assert_eq!(app.refs.as_ref().unwrap().filter, "sSbt");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// `U` asks to undo the newest change from every view; in staging `A`
    /// unstages all now that `u` is the Undo view.
    #[test]
    fn capital_u_undoes_from_every_view_and_capital_a_unstages() {
        use crate::app::features::undo::UndoAction;
        use crate::app::models::ConfirmAction;
        let (mut app, dir) = app("views-undo-key");
        crate::git::create_branch(&dir, "fresh", "main").unwrap();
        app.undo.record(
            &dir,
            UndoAction::BranchCreated {
                name: "fresh".into(),
                hash: crate::git::ref_hash(&dir, "refs/heads/fresh").unwrap(),
            },
        );
        for view in VIEW_KEYS {
            press(&mut app, '1');
            press(&mut app, view);
            press(&mut app, 'U');
            assert!(
                matches!(app.mode(), Mode::Confirm(ConfirmAction::RefOp { .. }, true)),
                "U asks in view {view}"
            );
            press(&mut app, 'n'); // No
            assert_eq!(app.current_view(), view_of_key(view));
        }

        // Staging: a stages all, A unstages all, u leaves for the Undo view.
        std::fs::write(dir.join("b.txt"), "edited\n").unwrap();
        std::fs::write(dir.join("new.txt"), "x\n").unwrap();
        press(&mut app, '4');
        let staged = |app: &App| {
            let staging = app.staging.as_ref().unwrap();
            staging
                .files
                .iter()
                .filter(|file| file.stage_state == crate::git::StageState::Staged)
                .count()
        };
        // The list is read in the background after each of them. With
        // the untracked file `a` asks: everything is the second answer.
        let stage_all = |app: &mut App| {
            press(app, 'a');
            arrow(app, KeyCode::Down);
            arrow(app, KeyCode::Enter);
            app.finish_staging_reading();
        };
        stage_all(&mut app);
        assert_eq!(staged(&app), 2);
        press(&mut app, 'A');
        app.finish_staging_reading();
        assert_eq!(staged(&app), 0);
        stage_all(&mut app);
        press(&mut app, 'u');
        assert_eq!(
            app.current_view(),
            Some(7),
            "u is the Undo view, not unstage"
        );
        press(&mut app, '4');
        app.finish_staging_reading();
        assert_eq!(staged(&app), 2, "nothing was unstaged by u");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    fn mouse(app: &mut App, kind: crossterm::event::MouseEventKind, column: u16, row: u16) {
        app.handle_mouse(crossterm::event::MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        });
    }

    /// Press on a border, drag, release.
    fn drag(app: &mut App, from: (u16, u16), to: (u16, u16)) {
        use crossterm::event::{MouseButton, MouseEventKind};
        mouse(app, MouseEventKind::Down(MouseButton::Left), from.0, from.1);
        mouse(app, MouseEventKind::Drag(MouseButton::Left), to.0, to.1);
        mouse(app, MouseEventKind::Up(MouseButton::Left), to.0, to.1);
    }

    /// Every border of every view can be dragged, and each view keeps the
    /// sizes it was given: none of them moves another view's panes.
    #[test]
    fn every_view_resizes_its_own_panes() {
        use crate::settings::Splits;
        use ratatui::layout::Rect;
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 160, 40))));
        let (mut app, dir) = app("views-resize");
        assert_eq!(app.splits, Splits::DEFAULT);

        // Stashes: list | changes, and the details under them.
        press(&mut app, '5');
        let (list, diff, details) = app.stash_regions().unwrap();
        drag(&mut app, (diff.x, list.y + 2), (100, list.y + 2));
        drag(&mut app, (5, details.y), (5, details.y - 3));
        let (list, _, details_now) = app.stash_regions().unwrap();
        assert_eq!((app.splits.stashes.list_pct, list.width), (62, 99));
        assert_eq!(details_now.height, details.height + 3);

        // Undo: the same two borders, its own numbers.
        press(&mut app, 'u');
        let (list, changes, details) = app.undo_regions().unwrap();
        assert_eq!(details.height, 10, "its default, not the stashes' new size");
        drag(&mut app, (changes.x - 1, list.y + 1), (40, list.y + 1));
        drag(&mut app, (5, details.y), (5, details.y + 4));
        assert_eq!((app.splits.undo.list_pct, app.splits.undo.details_height), (25, 6));

        // Branches and tags: list | commits, commits / changes, details.
        press(&mut app, '2');
        let (list, commits, changes, details) = app.refs_regions().unwrap();
        assert_eq!(list.width, 99, "62 % by default");
        drag(&mut app, (commits.x, list.y + 2), (80, list.y + 2));
        let (_, commits, changes_before, _) = app.refs_regions().unwrap();
        assert_eq!((app.splits.refs.list_pct, changes.y), (50, changes_before.y));
        drag(&mut app, (commits.x + 4, changes_before.y), (commits.x + 4, 20));
        let (_, _, changes_now, _) = app.refs_regions().unwrap();
        assert!(changes_now.y.abs_diff(20) <= 1, "{changes_now:?}");
        drag(&mut app, (5, details.y), (5, details.y - 2));
        assert_eq!(app.splits.refs.details_height, 10);
        // The same sizes in the three lists of that screen.
        press(&mut app, '3');
        assert_eq!(app.refs_regions().unwrap().0.width, 80);

        // Staging: list | diff.
        press(&mut app, '4');
        let (list, diff, _) = app.staging_regions().unwrap();
        drag(&mut app, (diff.x, list.y + 1), (48, list.y + 1));
        assert_eq!(app.splits.staging.list_pct, 30);

        // The commit list is as it was, and so is what the others have of it.
        let d = Splits::DEFAULT;
        assert_eq!(
            (app.splits.list_pct, app.splits.details_height, app.splits.diff_info_pct),
            (d.list_pct, d.details_height, d.diff_info_pct)
        );
        assert_eq!(app.splits.stashes.list_pct, 62);
        // A drag past the end stops at the limits.
        press(&mut app, '5');
        let (list, diff, _) = app.stash_regions().unwrap();
        drag(&mut app, (diff.x, list.y + 2), (159, list.y + 2));
        assert_eq!(app.splits.stashes.list_pct, 85);
        // A press that is on no border starts nothing.
        mouse(
            &mut app,
            crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
            20,
            list.y + 3,
        );
        assert!(app.resize_drag.is_none());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// `v` is each view's own: hiding the panes of one list hides them in
    /// no other, and the answer is still there after going elsewhere.
    #[test]
    fn each_view_keeps_its_own_v() {
        use ratatui::layout::Rect;
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 160, 40))));
        let (mut app, dir) = app("views-v");
        let refs_side = |app: &App| app.refs_regions().unwrap().1.width > 0;
        let undo_side = |app: &App| app.undo_regions().unwrap().1.width > 0;

        press(&mut app, '2');
        assert!(refs_side(&app), "shown by default");
        press(&mut app, 'v');
        assert!(!refs_side(&app));
        // Remote and tags are not touched by it.
        press(&mut app, '2');
        assert!(refs_side(&app), "remote has its own");
        press(&mut app, '3');
        assert!(refs_side(&app), "tags too");
        press(&mut app, 'v');
        press(&mut app, '2');
        assert!(!refs_side(&app), "local is still hidden");
        // Through every other view and back.
        for away in ['1', '4', '5', 'u'] {
            press(&mut app, away);
            press(&mut app, '2');
            assert!(!refs_side(&app), "local after view {away}");
            press(&mut app, '2');
            assert!(refs_side(&app), "remote after view {away}");
        }
        press(&mut app, '1');
        press(&mut app, 'b');
        assert!(!refs_side(&app), "B opens local as it was left");
        press(&mut app, '1');
        press(&mut app, 't');
        assert!(!refs_side(&app), "T opens tags as they were left");
        app.process_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        assert!(refs_side(&app), "remote, by the arrow");

        // Undo has its own as well, kept the same way.
        press(&mut app, 'u');
        assert!(undo_side(&app));
        press(&mut app, 'v');
        press(&mut app, '1');
        press(&mut app, 'u');
        assert!(!undo_side(&app));
        press(&mut app, 'b');
        press(&mut app, 'b');
        assert!(refs_side(&app), "remote");

        // A narrow terminal shows no side panes and changes no answer.
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 90, 40))));
        assert!(!refs_side(&app));
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 160, 40))));
        assert!(refs_side(&app));
        // What is saved on quit.
        assert_eq!(
            app.side_panes,
            crate::settings::SidePanes {
                local: false,
                remote: true,
                tags: false,
                undo: false,
                options: true,
                repos: true,
                reflog: true,
            }
        );
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// What the status row says about the commit list — the search
    /// position with its keys, the hint of a collapsed row, the loading
    /// count — is said in the commit list only; a message is said everywhere.
    #[test]
    fn commit_list_status_stays_in_the_commit_list() {
        use ratatui::{Terminal, backend::TestBackend};
        let (mut app, dir) = app("views-status");
        let last_row = |app: &mut App| -> String {
            let mut terminal = Terminal::new(TestBackend::new(160, 40)).unwrap();
            terminal
                .draw(|frame| crate::ui::render(frame, app))
                .unwrap();
            let buffer = terminal.backend().buffer();
            (0..160).map(|x| buffer[(x, 39)].symbol().to_string()).collect()
        };
        let list_status = |app: &App| -> String {
            (crate::ui::screens::details::status_line_content(app).spans.iter())
                .map(|span| span.content.to_string())
                .collect()
        };
        // A search with matches, and history still being read.
        app.search.matches = vec![0, 1, 2];
        app.history_loading = true;
        for view in ['2', '3', '5', 'u'] {
            app.history_loading = false; // views open only on a loaded list
            press(&mut app, '1');
            press(&mut app, view);
            app.history_loading = true;
            app.status_message = Some("A message of the view.".into());
            let row = last_row(&mut app);
            assert!(row.contains("A message of the view."), "view {view}: {row}");
            for foreign in ["Search", "n/N", "only matches", "loading full history"] {
                assert!(!row.contains(foreign), "{foreign:?} in view {view}: {row}");
            }
            // No message: only the repository's name at the right end,
            // not the loading count.
            app.status_message = None;
            assert_eq!(last_row(&mut app).trim(), app.repo_name, "view {view}");
        }
        // The commit list still says all of it.
        let status = list_status(&app);
        assert!(status.contains("Search 1/3") && status.contains("n/N"), "{status}");
        // The cursor on a collapsed branch there: its hint is the list's too.
        app.visible = vec![crate::app::models::VisibleRow::CollapsedBranch {
            merge_hash: "m".into(),
            count: 5,
        }];
        app.list_state.select(Some(0));
        assert!(list_status(&app).contains("5 commits hidden"));
        app.status_message = Some("Still the view's own.".into());
        let row = last_row(&mut app);
        assert!(row.contains("Still the view's own.") && !row.contains("hidden"), "{row}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The first line starts with the program's name, in every view and at
    /// every width; a click on it opens About, and any key or click closes
    /// that without reaching the screen behind.
    #[test]
    fn name_first_and_a_click_on_it_opens_about() {
        use crossterm::event::{MouseButton, MouseEventKind};
        use ratatui::layout::Rect;
        use ratatui::style::Color;
        use ratatui::{Terminal, backend::TestBackend};
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 160, 40))));
        let (mut app, dir) = app("views-name");
        for width in [200u16, 160, 99, 60] {
            let text = drawn(&app, width);
            assert!(text.starts_with("\u{2502} ghh \u{2502} 1 List"), "{width}: {text}");
            let layout = app.title_layout(width);
            assert_eq!(layout.name, (2, 5));
            assert_eq!(layout.strip[0].1, 8, "the views start after it");
        }
        let line = crate::ui::helpers::view_title(&app.title_layout(160), 1);
        let name = line.spans.iter().find(|span| span.content == "ghh").unwrap();
        assert_eq!(name.style.fg, Some(Color::Yellow));

        // The views are still where a click finds them.
        let layout = app.title_layout(160);
        let (_, start, _) = layout.strip[4].clone();
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), start + 1, 0);
        assert_eq!(app.current_view(), Some(6));
        assert!(!app.show_about);

        // A click on the name, from any view.
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), 3, 0);
        assert!(app.show_about && app.current_view() == Some(6));
        let mut terminal = Terminal::new(TestBackend::new(160, 40)).unwrap();
        terminal
            .draw(|frame| crate::ui::render(frame, &mut app))
            .unwrap();
        let screen: String = (terminal.backend().buffer().content().iter())
            .map(|cell| cell.symbol())
            .collect();
        assert!(screen.contains(" About ") && screen.contains("GIT Handy Helper"));
        assert!(screen.contains(&format!("Version   {}", env!("CARGO_PKG_VERSION"))));
        // A key closes it and does nothing else: 1 is not a view switch here.
        press(&mut app, '1');
        assert!(!app.show_about);
        assert_eq!(app.current_view(), Some(6));
        // q closes it too, and does not quit.
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), 2, 0);
        assert!(app.show_about);
        assert!(!app.process_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)));
        assert!(!app.show_about);
        // A click anywhere closes it and selects nothing behind.
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), 2, 0);
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), start + 1, 0);
        assert!(!app.show_about && app.current_view() == Some(6));
        // The dividers around the name are no buttons.
        for column in [0, 1, 5, 6] {
            mouse(&mut app, MouseEventKind::Down(MouseButton::Left), column, 0);
            assert!(!app.show_about, "column {column}");
        }
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// One rule: PgUp / PgDn (and p / P, g / G) drive the pane that has
    /// the focus — the list first, the pane beside it after Tab.
    #[test]
    fn paging_keys_drive_the_focused_pane_in_every_view() {
        use crate::app::features::undo::UndoAction;
        use ratatui::layout::Rect;
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 160, 40))));
        let (mut app, dir) = app("views-paging");
        let key = |app: &mut App, code| {
            app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
        };

        // Branches: the list; then the commits; then (past the Files
        // column) the changes.
        press(&mut app, '2');
        let refs = app.refs.as_mut().unwrap();
        refs.select_by(isize::MIN);
        let rows = refs.rows.len();
        assert!(rows >= 3);
        key(&mut app, KeyCode::PageDown);
        let refs = app.refs.as_mut().unwrap();
        assert_eq!(refs.list_state.selected(), Some(rows - 1), "the list paged");
        assert_eq!((refs.side.selected, refs.side.changes_scroll), (0, 0));
        key(&mut app, KeyCode::PageUp);
        assert_eq!(app.refs.as_ref().unwrap().list_state.selected(), Some(0));
        let refs = app.refs.as_mut().unwrap();
        refs.preview = (0..30)
            .map(|n| crate::git::RefLogLine {
                hash: format!("{n:07}"),
                short_hash: format!("{n:07}"),
                date: String::new(),
                author: String::new(),
                subject: String::new(),
                only_here: false,
            })
            .collect();
        refs.side.changes = (0..200).map(|n| n.to_string()).collect();
        key(&mut app, KeyCode::Tab);
        key(&mut app, KeyCode::PageDown);
        let refs = app.refs.as_ref().unwrap();
        assert!(refs.side.selected > 1 && refs.list_state.selected() == Some(0));
        key(&mut app, KeyCode::Tab);
        key(&mut app, KeyCode::Tab);
        key(&mut app, KeyCode::PageDown);
        let refs = app.refs.as_ref().unwrap();
        assert!(refs.side.changes_scroll > 1);
        key(&mut app, KeyCode::Home);
        assert_eq!(app.refs.as_ref().unwrap().side.changes_scroll, 0);

        // Undo: the list, then (past the Files column) the changes.
        for name in ["one", "two", "three"] {
            app.undo.record(
                &dir,
                UndoAction::BranchRenamed {
                    old: name.into(),
                    new: format!("{name}-2"),
                },
            );
        }
        press(&mut app, 'u');
        key(&mut app, KeyCode::PageDown);
        let view = app.undo_view.as_mut().unwrap();
        assert_eq!((view.list_state.selected(), view.changes_scroll), (Some(2), 0));
        view.changes = (0..200).map(|n| n.to_string()).collect();
        key(&mut app, KeyCode::Tab);
        key(&mut app, KeyCode::Tab);
        key(&mut app, KeyCode::PageDown);
        let view = app.undo_view.as_ref().unwrap();
        assert!(view.changes_scroll > 1 && view.list_state.selected() == Some(2));
        key(&mut app, KeyCode::PageUp);
        assert_eq!(app.undo_view.as_ref().unwrap().changes_scroll, 0);

        // Stashes: the list, then (past the Files column) the changes.
        for n in 0..3 {
            std::fs::write(dir.join("b.txt"), format!("stashed {n}\n")).unwrap();
            run(&dir, &["stash", "-q"]);
        }
        press(&mut app, '5');
        key(&mut app, KeyCode::PageDown);
        let stash = app.stash.as_mut().unwrap();
        assert_eq!((stash.list_state.selected(), stash.diff_scroll), (Some(2), 0));
        stash.diff_lines = (0..200).map(|n| n.to_string()).collect();
        key(&mut app, KeyCode::Tab);
        key(&mut app, KeyCode::Tab);
        key(&mut app, KeyCode::PageDown);
        let stash = app.stash.as_ref().unwrap();
        assert!(stash.diff_scroll > 1 && stash.list_state.selected() == Some(2));

        // The debug screen pages by what it shows: 40 rows less title,
        // hint, borders and one line kept.
        let step = |app: &mut App, code| app.handle_debugger(KeyEvent::new(code, KeyModifiers::NONE));
        app.event_bus.scroll = 0;
        step(&mut app, KeyCode::PageUp);
        assert_eq!(app.event_bus.scroll, 35);
        step(&mut app, KeyCode::Char('P'));
        assert_eq!(app.event_bus.scroll, 70);
        step(&mut app, KeyCode::PageDown);
        step(&mut app, KeyCode::Char('p'));
        step(&mut app, KeyCode::Char('p'));
        assert_eq!(app.event_bus.scroll, 0, "stops at the newest");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Where a digit is text it stays text, and staging keeps its rule.
    #[test]
    fn digits_are_text_while_typing_and_staging_waits_for_history() {
        let dir = repo("views-text");
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;

        press(&mut app, '2');
        press(&mut app, '/');
        press(&mut app, '5');
        assert_eq!(app.current_view(), Some(2));
        assert_eq!(app.refs.as_ref().unwrap().filter, "5");
        app.process_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

        // The name of a new branch may hold digits.
        press(&mut app, 'B');
        press(&mut app, '6');
        assert!(matches!(app.mode(), Mode::RefChoice));
        assert_eq!(
            app.ref_choice.as_ref().unwrap().input.as_ref().unwrap().1,
            "6"
        );
        app.process_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

        // Staging opens while the history still loads, and the arrows go
        // on from it: no view is out of reach during a long load.
        app.history_loading = true;
        press(&mut app, '4');
        assert_eq!(app.current_view(), Some(5), "staging does not wait for the history");
        app.process_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(app.current_view(), Some(6), "on to the stashes");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

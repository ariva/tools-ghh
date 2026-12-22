//! Help popup content per screen.

use crate::app::App;
use crate::app::models::Mode;

/// What opens from everywhere, under the help of every view: the debug log
/// (`features::debug_log`) and the shell (`features::shell`).
const EVERYWHERE_HELP: [&str; 26] = [
    "── Debug log ──",
    "F12        open the debug log, also while text is typed: what each key",
    "           did, the messages of the status line, what was read and how",
    "           long it took (also Ctrl+J / Ctrl+Shift+J)",
    "── Shell ──",
    "!          your shell in a popup, in the folder of the repository:",
    "           its completion and history, vim, git rebase -i. Every key",
    "           goes to it. It is a shell: a command can change or delete",
    "           anything, and u does not undo it",
    "Ctrl+\\      in the popup: hide it; the shell lives on, ! shows it",
    "           again as it was. The repository is read again",
    "exit       in the shell (or Ctrl+D): end it. q in ghh ends it too",
    "           Every repository has its own shell: it lives on while",
    "           another one is open (i) and is there again after coming",
    "           back; ! in the list of repositories marks those with one",
    "Shift+PgUp/PgDn, wheel",
    "           scroll back what was printed; any key returns to the end",
    "Mouse      on the popup: drag the title to move it, a border or",
    "           a corner to resize it; [-] or a click beside it hides",
    "           it, [+] or a double click on the title: whole screen,",
    "           lower half, back; [x] ends the shell, after a question",
    "           (Yes selected). Hidden: a click on \"! shell\" at the end",
    "           of the status row shows it",
    "$GHH_HASH $GHH_BRANCH $GHH_FILE $GHH_PATH",
    "           in the shell: the commit, branch, file and its full path",
    "           that were selected when the shell was started",
];

impl App {
    /// May `h` / `?` open the help now? Not where those keys are text: the
    /// search popup (it has a Help button), the edit form, the message
    /// editors (F1 there), a name popup, the refs filter, an option being
    /// typed.
    pub fn can_open_help(&self) -> bool {
        !matches!(
            self.mode(),
            Mode::Search
                | Mode::Edit
                | Mode::EditCommitMessage
                | Mode::EditCommitField
                | Mode::EditConflict
                | Mode::SquashMessage
                | Mode::RefChoice
        ) && !self.refs_filter_input()
            && !self.options_typing()
            && !self.repos_typing()
            && !self.reflog_typing()
            && !self.debug_log_typing()
    }

    /// Opens the help popup at its first line.
    pub(crate) fn open_help(&mut self) {
        self.show_help = true;
        self.help_scroll = 0;
        self.help_search = None;
    }

    /// Closes it, and the search in it.
    pub(crate) fn close_help(&mut self) {
        self.show_help = false;
        self.help_search = None;
    }

    /// Scrolls the help text by `lines` plus `pages` popup pages (negative =
    /// up), stopping at the first and the last line.
    pub(crate) fn scroll_help(&mut self, lines: isize, pages: isize) {
        let Some(popup) = self.help_popup_rect() else {
            return;
        };
        self.help_scroll = help_scroll_target(
            self.help_scroll,
            self.help_lines().len(),
            popup,
            lines,
            pages,
        );
    }

    /// One mouse wheel event over the help popup.
    pub(crate) fn wheel_help(&mut self, up: bool) {
        if self.help_results().is_some() {
            return self.scroll_help_results(!up);
        }
        let Some(popup) = self.help_popup_rect() else {
            return;
        };
        let max = crate::app::layout::help_max_scroll(self.help_lines().len(), popup);
        self.help_scroll = crate::app::layout::wheel_target(
            self.help_scroll,
            // What is on screen, not `help_scroll`: several wheel events can
            // arrive before the next draw.
            self.drawn_scroll.help,
            up,
            crate::app::layout::help_text_pane(popup),
        )
        .min(max);
    }

    /// Title of the help popup: of the mode it was opened from, or of the
    /// page a search led to.
    pub fn help_title(&self) -> String {
        match self.help_page() {
            Some((title, ..)) => title.to_string(),
            None => help_title_of(self.mode()).to_string(),
        }
    }

    /// The text of the help popup, one entry per row.
    pub fn help_lines(&self) -> Vec<String> {
        match self.help_page() {
            Some((_, lines, _)) => lines,
            None => self.own_help_lines(),
        }
    }

    /// The help of the mode on screen.
    pub(crate) fn own_help_lines(&self) -> Vec<String> {
        help_lines_of(self.mode(), self.show_commit_diff)
    }
}

/// Title of the help popup for the mode it is about.
pub(crate) fn help_title_of(mode: &Mode) -> &'static str {
    match mode {
        Mode::Normal => "Commit List Help",
        Mode::Search => "Search Help",
        Mode::Staging => "Staging Help",
        Mode::Stash => "Stash Help",
        Mode::Refs => "Branches and Tags Help",
        Mode::UndoList => "Undo Help",
        Mode::Options => "Options Help",
        Mode::Repos => "Repositories Help",
        Mode::Reflog => "Reflog Help",
        Mode::Compare => "Compare Help",
        Mode::Conflict => "Conflict Help",
        Mode::EditConflict => "Conflict Text Help",
        Mode::Squash => "Squash Help",
        Mode::Move => "Move Commit Help",
        Mode::Edit => "Edit Help",
        Mode::Confirm(..) => "Confirm Help",
        Mode::EditCommitMessage | Mode::EditCommitField | Mode::SquashMessage => {
            "Message Editor Help"
        }
        Mode::Debugger => "Debug Log Help",
        _ => "Help",
    }
}

/// The help text of a mode, one entry per row of the popup.
/// Rows are written to fit the popup's width; a row starting with `─`
/// is a section divider. This is the in-app copy of what README.md
/// says about keys: change both together. `with_diff`: the commit list
/// shows its diff pane, whose keys are named too.
pub(crate) fn help_lines_of(mode: &Mode, with_diff: bool) -> Vec<String> {
    let mut lines = view_help_lines(mode, with_diff);
    // Keys of every view; not of the popups and
    // editors, where `!` is text or nothing.
    if matches!(
        mode,
        Mode::Normal
            | Mode::Staging
            | Mode::Stash
            | Mode::Refs
            | Mode::UndoList
            | Mode::Options
            | Mode::Repos
            | Mode::Reflog
            | Mode::Compare
            | Mode::Conflict
            | Mode::Squash
            | Mode::Move
    ) {
        lines.extend(EVERYWHERE_HELP.iter().map(|line| line.to_string()));
    }
    lines
}

/// The same without the keys every view shares.
fn view_help_lines(mode: &Mode, with_diff: bool) -> Vec<String> {
    match mode {
        Mode::Normal => {
            // Lines starting with `─` are section dividers; the popup
            // draws them in the border colour (ui/popups/help.rs).
            let mut lines: Vec<String> = vec![
                "── Move around ──".into(),
                "j/k, ↑/↓   navigate commits".into(),
                "PgUp/PgDn  jump by page (also P / p)".into(),
                "g / G      jump top / bottom".into(),
                "C-M-d/u    jump halfway toward bottom / top".into(),
                "{ / }      previous / next branch- or tag-labeled commit".into(),
                "[ / ]      first parent / nearest child".into(),
                "── Merges and branches ──".into(),
                "m          jump to the merge (PR) that brought commit to mainline;".into(),
                "           in a merge view: to the merge inside the view (or its".into(),
                "           header row), a level up with each press".into(),
                "M          back to where a jump (m, or Enter on a line of a".into(),
                "           diff) started, one step a press".into(),
                "\\, S-Enter drill into containing merge (PR), commit stays selected;".into(),
                "           in a merge view: one level down, into the merge inside".into(),
                "           the view that brought the commit in".into(),
                "B / T      new branch / new tag at the selected commit (a name".into(),
                "           is asked; U undoes). Also in the . menu".into(),
                "Enter      drill into merge/collapsed branch commits".into(),
                "Esc, Bksp  back to outer commit list".into(),
                "Space      collapse/expand merge branch".into(),
                "── Search ──".into(),
                "/          search commits".into(),
                "n / N      next / previous search match".into(),
                ":          go: a row number, or the nearest commit that matches a".into(),
                "           hash, author X, file X, msg X or code X (a X, f X, m X,".into(),
                "           c X); Enter goes, n / N go on from there, Esc closes it;".into(),
                "           Up / Down in the bar: what it went to before".into(),
                "z          show only the search matches (again: all commits)".into(),
                "Z          clear search (matches + filter). So does Esc on the list".into(),
                "           (Esc again: out of a merge view) and Enter in an empty".into(),
                "           : bar".into(),
                "── View ──".into(),
                "v          toggle diff pane".into(),
            ];
            // These keys exist only while the diff pane is shown.
            if with_diff {
                lines.push("Tab        switch focus list/info/files/diff".into());
                lines.push("           in Files: j/k p/P g/G pick a file (only its".into());
                lines.push("           changes) or All files; a click does the same".into());
                lines.push("PgUp/PgDn  page list or scroll diff (also P / p)".into());
                lines.push("Esc        focus back to the list (v hides the diff)".into());
                lines.push("/          in the diff pane: find a text in the diff (Ctrl+F from any".into());
                lines.push("           pane); it is marked as it is typed. Enter keeps it, Esc".into());
                lines.push("           goes back. n / N there: next / previous match (] / [ from".into());
                lines.push("           any pane); z: only the lines with a match, or all again;".into());
                lines.push("           Z or Esc drops the search. Small letters find either case.".into());
                lines.push("           In the files pane / finds a file by its path, with the same".into());
                lines.push("           n / N, z (only the files found) and Z. . or a right click on".into());
                lines.push("           a file or in the diff: its menu (copy the path, the file's".into());
                lines.push("           history, copy the diff, open in $EDITOR, the search)".into());
                lines.push(":          in the diff pane: go to a line of the file shown".into());
                lines.push("Shift+↑/↓  in the diff pane: mark a line (a click does too), then".into());
                lines.push("           ↑ / ↓ mark another, Enter goes to the commit that wrote".into());
                lines.push("           it before, again further back; Esc drops the mark.".into());
                lines.push("           The menu of a diff has it for the line under the mouse".into());
                lines.push("~          diff: wrap long lines, or cut them at the border".into());
                lines.push("#          diff: hide / show the line numbers (before, after)".into());
                lines.push("           A darker ground in a red and a green line: the words".into());
                lines.push("           that changed (on / off in the menu of the diff)".into());
                lines.push("Shift+←/→  diff: sideways while long lines are cut (also ( and ),".into());
                lines.push("           the wheel with Shift); ^ / $: start / end of the line".into());
            }
            lines.extend(
                [
                    "l / L      cycle focused (gitk) / graph / simple view (L reverse)",
                    "O          commit order: topological / strictly by date",
                    ".          open pane context menu (copy, new branch / tag here,",
                    "           branches at this commit, edit, squash)",
                    "           section compare: this commit with the uncommitted",
                    "           changes; section on GitHub (GitLab, …): its page or its",
                    "           pull request in the browser, or the web address",
                    "|          compare two: mark this commit (◆), then | on another",
                    "           commit, branch or tag. On the marked one: unmark. While",
                    "           one is marked the menu has only what is about it",
                    "── Commit, rewrite, stash ──",
                    "e          edit selected commit",
                    "E          move commit up/down (rewrites history)",
                    "           only commits above the newest merge; clean working tree;",
                    "           not in a drill view or filtered list",
                    "C          open squash picker (combine commits)",
                    "s          open staging (also Enter on row 0: uncommitted changes)",
                    "           on row 0: Tab to Details, then j/k p/P g/G scroll its files;",
                    "           \\ there: untracked folders as one line each, or every file",
                    "S          browse stashes (view / apply / pop / drop)",
                    "W          stash the uncommitted changes: asks for a name and what",
                    "           to take (all, with new files, only what is staged)",
                    "b / t      branches / tags: list, switch, create, rename, delete",
                    "-          switch to the branch checked out before",
                    "U          undo the last change made through ghh: a switch, a delete,",
                    "           a commit, a squash, an edit, a move, a stash, a push that",
                    "           made a new branch or tag on the remote, a discard, ...",
                    "u          the undo list: any change, in any order",
                    "o          options: every setting, changed there",
                    "i          repositories: open another one in this ghh",
                    "── Views ──",
                    "1…6        1 this list, 2 branches (again: local / remote), 3 tags,",
                    "           4 staging, 5 stashes, 6 reflog — from any of them",
                    "i u o      repositories / undo list / options: the last three",
                    "           of the first line",
                    "←→         previous / next view; a click on the first line too",
                    "> / <      more / earlier key hints on the first line (narrow",
                    "           terminal); a click on …› or ‹… does the same. The hints",
                    "           are those of the pane that has the focus (Tab)",
                    "── Other ──",
                    "f          fetch all remotes (background; works in every view)",
                    "F          pull: fetch, then bring the current branch up to date",
                    "           with what it tracks. A fast-forward runs by itself;",
                    "           uncommitted changes are kept (asks when the pull",
                    "           rewrites one of their files: stash, pull, put back).",
                    "           Both have new commits: asks rebase or merge. A conflict:",
                    "           resolve, mark in staging (Space), F continues or aborts.",
                    "           U undoes a pull",
                    ".  menu    in it: ↑/↓ (j/k) around the ends, PgUp/PgDn (P/p),",
                    "           Home/End (g/G), a digit or Enter runs an item, Esc closes",
                    "           also: Pull, Revert commit; and, below the line, Reset",
                    "           branch to here (soft): commits above leave the branch,",
                    "           their changes stay staged. Asks about uncommitted",
                    "           changes first (stash offered), then a DANGER confirm.",
                    "           U undoes it",
                    "w          push the current branch up to the selected commit:",
                    "           newer commits stay local (asks first). Refused by git",
                    "           because the remote has other commits: a force-push is",
                    "           offered (DANGER; not for the main branch unless allowed).",
                    "           The branch tracks a remote branch of another name: asks",
                    "           where to push, its own name first",
                    "R          revert the selected commit: a new commit on the current",
                    "           branch takes its changes back, no history is rewritten",
                    "           (asks first; uncommitted changes are stashed and put",
                    "           back). Says why when it cannot: a merge, a detached",
                    "           HEAD, an operation in progress, changes already gone.",
                    "           A conflict: resolve, mark in staging (Space), c continues",
                    "           or cancels. U undoes a revert",
                    "D          delete the selected commit from the branch: the commits",
                    "           above it are applied again without it (asks first, No",
                    "           preselected; DANGER when the commit is on the remote).",
                    "           Only above the newest merge, with no uncommitted changes",
                    "           of tracked files. A conflict: resolve, stage, E continues",
                    "           or aborts. U brings the commit back. Setting",
                    "           delete_commit: no = the key and the menu entry are off",
                    "A          put what is staged into the selected commit: it keeps its",
                    "           message, author and date, it and the commits above it",
                    "           get new hashes (asks first; DANGER when the commit is on",
                    "           the remote). What is not staged is not touched. A change",
                    "           that does not fit there: nothing is done, the commit in",
                    "           the way is named. U gives the staged changes back. The",
                    "           last commit: also m in staging",
                    "mouse      a click on ghh in the first line: About (version,",
                    "           build, author); any key closes it",
                    "session    ghh starts where you left: view, selection, merge view,",
                    "           search inputs (run again: setting restore_search),",
                    "           branches sort / filter (ghh --fresh: not once; setting",
                    "           restore_session). confirm_quit: q asks first.",
                    "questions  Enter takes the filled answer, y / n answer at once.",
                    "           Setting advanced_git_user: Yes is the filled one on",
                    "           every question, DANGER ones too (No preselected: off)",
                    "           Another ghh saved a session meanwhile: q asks which to keep",
                    "diffs      read in the background: the selected commit first, then",
                    "           the rows around the cursor (setting preload_diffs)",
                    "r, F5      reload the list (after a commit, pull or branch",
                    "           switch outside ghh; row 0 and labels follow alone;",
                    "           setting watch_reload: the list reloads alone too)",
                    "           merge views, collapsed merges and searches come back",
                    "h / ?      open help; / in it finds an action or a key",
                    "Ctrl+L     repaint screen (fix rendering artifacts)",
                    "mouse      drag pane borders to resize (saved on quit); a double",
                    "           click is Enter where Enter acts (row 0, a merge, a",
                    "           hidden row); on a plain commit it selects the word",
                    "q          quit",
                ]
                .map(String::from),
            );
            lines
        }
        Mode::Staging => vec![
            "── Move around ──".into(),
            "Tab        switch file list / diff".into(),
            "j/k, ↑/↓   navigate file list or scroll diff".into(),
            "PgUp/PgDn  page file list or diff (also P / p)".into(),
            "[U]        a file in conflict (a pull or rebase stopped on it):".into(),
            "           listed first; Enter (or a double click) opens it to".into(),
            "           choose between the two sides, Space marks it resolved".into(),
            "           (asks while it has conflicts). No commit from here".into(),
            "           while the operation is open — F continues a pull,".into(),
            "           c (or Enter) a cherry-pick or a revert".into(),
            "g / G      first / last file, top / end of diff".into(),
            "mouse      a click on a file selects it and shows its diff (it".into(),
            "           stages nothing); a double click stages / unstages it,".into(),
            "           as Space; the wheel moves the selection or".into(),
            "           scrolls the diff; drag the border to resize".into(),
            "/          in the diff pane: find a text in the diff (Ctrl+F from any".into(),
            "           pane); it is marked as it is typed. Enter keeps it, Esc".into(),
            "           goes back. n / N there: next / previous match (] / [ from".into(),
            "           any pane); z: only the lines with a match, or all again;".into(),
            "           Z or Esc drops the search. Small letters find either case.".into(),
            "           In the files pane / finds a file by its path, with the same".into(),
            "           n / N, z (only the files found) and Z. . or a right click on".into(),
            "           a file or in the diff: its menu (copy the path, the file's".into(),
            "           history, copy the diff, open in $EDITOR, the search)".into(),
            ":          in the diff pane: go to a line of the file shown".into(),
            "~          diff: wrap long lines, or cut them at the border".into(),
            "#          diff: hide / show the line numbers (before, after)".into(),
            "           A darker ground in a red and a green line: the words".into(),
            "           that changed (on / off in the menu of the diff)".into(),
            "Shift+←/→  diff: sideways while long lines are cut (also ( and ),".into(),
            "           the wheel with Shift); ^ / $: start / end of the line".into(),
            "── Stage and commit ──".into(),
            "Space      stage / unstage selected file, move to the next".into(),
            "           list order: staged, unstaged, untracked".into(),
            "           under the panes: files (+new ~modified -deleted) and".into(),
            "           lines (+added -deleted), staged and not staged".into(),
            "           In the diff (Tab): one hunk is marked, Space stages or".into(),
            "           unstages it alone and the mark goes on to the next.".into(),
            "           J / K mark the next hunk / the one before. A click".into(),
            "           marks one too. Binary files go only as a whole".into(),
            "Shift+↓/↑  diff: pick changed lines of the hunk, more or fewer:".into(),
            "           Space takes only those. ↓ / ↑ (j / k) then go to another".into(),
            "           line, Esc back to the whole hunk".into(),
            "a / A      stage all / unstage all".into(),
            "           a asks when untracked files would go along: the".into(),
            "           changed files only (Enter), or everything".into(),
            "           Staging runs beside ghh: a large file or many files".into(),
            "           are named on the status line with their seconds, the".into(),
            "           lists stay free; what writes the index waits. Esc stops".into(),
            "           it (nothing is staged); q asks once, the second quits".into(),
            "\\          untracked files: every file on its own row, or a folder".into(),
            "           git knows no file of as one row (as git status prints".into(),
            "           it). The setting `Untracked files in staging`".into(),
            "Enter      on a folder row: into the folder (a double click too);".into(),
            "           the list shows only what is in it. Esc / Backspace: up".into(),
            "           one folder, from the top level out of staging. Space on".into(),
            "           the row stages the folder. Inside a folder a / A are for".into(),
            "           that folder only; a commit takes all that is staged".into(),
            "[R]        a folder that is a git repository of its own, not a".into(),
            "           submodule: listed last, a leaves it out. Space on it".into(),
            "           makes it a submodule: URL of its remote (a choice of".into(),
            "           several, typed or pasted when none); asks first.".into(),
            "           Not for a worktree of another repository (.git is a".into(),
            "           file): the diff pane says why and what to do instead.".into(),
            "           Space on the staged submodule takes it back, with".into(),
            "           its section of .gitmodules; A does too, with the rest".into(),
            "Enter      write the message and commit (needs staged files);".into(),
            "           with the setting `Enter in staging: fixup` it does".into(),
            "           what m does, once there is a commit".into(),
            "c          write the message and commit, whatever the setting".into(),
            "           U undoes a commit: its changes are staged again".into(),
            "m          put the staged changes into the last commit: no".into(),
            "           message, the commit keeps its own and gets a new hash".into(),
            "           (git commit --amend --no-edit). Asks first and names".into(),
            "           the commit; DANGER, No preselected, when it is already".into(),
            "           on the remote. Not into a merge commit. U undoes it:".into(),
            "           the commit as it was, the changes staged again".into(),
            "x          discard the changes of the file that are not staged: it".into(),
            "           goes back to what is staged, or to the last commit.".into(),
            "           Asks first (DANGER, No preselected). Not on a staged".into(),
            "           row, a new file or a file in conflict. U undoes it:".into(),
            "           the changes are back, not staged".into(),
            "           In the diff: only the marked hunk, or the picked lines.".into(),
            "           The question shows them; U puts them back while the".into(),
            "           file was not changed since".into(),
            "X          discard the changes of every file, asked the same way".into(),
            "           (inside a folder: of the files in it); new files and what".into(),
            "           is staged stay".into(),
            "d          delete the untracked file or folder under the cursor".into(),
            "           (git has no copy of it). Asks first (DANGER, No".into(),
            "           preselected). Not on a file git knows. U undoes it:".into(),
            "           the files are kept inside .git until then. Ignored".into(),
            "           files stay. A big delete (Options: Big delete of new".into(),
            "           files) says how much stays in .git, or is not kept.".into(),
            "           It runs beside the UI and counts the files it reads;".into(),
            "           Esc stops it then, and nothing is deleted. Its undo".into(),
            "           runs beside the UI too".into(),
            "D          delete every untracked file, asked the same way (inside".into(),
            "           a folder: those below it)".into(),
            "W          stash staged and not staged changes; asks for a name and".into(),
            "           what to take: all (new files only when staged), all and".into(),
            "           the new files, only what is staged, or only the file".into(),
            "           under the cursor (also in the menu of the file).".into(),
            "           S shows the stashes. U undoes it: the stash is popped".into(),
            "           in the editor: Enter adds a line, Ctrl+Shift+Enter or".into(),
            "           Ctrl+S executes the selected button, Tab switches".into(),
            "           Save / Cancel, Esc view mode, Ctrl+V pastes".into(),
            "           view mode: cc (or dd) cuts the line, yy copies it,".into(),
            "           p / P paste below / above, Alt+↑↓ (Alt+j/k) move it".into(),
            "── Views ──".into(),
            "1…6 ←→     views: 1 commit list, 2 branches, 3 tags, 5 stashes,".into(),
            "           6 reflog".into(),
            "b t S      branches / tags / stashes".into(),
            "i u o      repositories / undo list / options; U undoes".into(),
            "-          switch to the branch checked out before".into(),
            "── Other ──".into(),
            "r          reload status now (changes made outside show".into(),
            "           by themselves within a few seconds)".into(),
            "           The files are read in the background: the screen".into(),
            "           opens with the last known list, the status line".into(),
            "           says Refreshing… until the reading is in".into(),
            "Esc        diff: back to file list; file list: back to commits".into(),
            "Backspace  same as Esc".into(),
            "h / ?      open help; / in it finds an action or a key".into(),
            "q          quit".into(),
        ],
        Mode::Search => {
            let mut lines: Vec<String> = vec![
                "── Keys ──".into(),
                "Tab        autocomplete or next field".into(),
                "↑/↓        previous / next field".into(),
                "Enter      search".into(),
                "Esc        close search".into(),
                "M-Bksp     clear field (also Ctrl+U)".into(),
                "←/→        in the text; → at its end goes to [ OR ] and".into(),
                "           [ clear ] of the field, Enter or Space presses,".into(),
                "           ← comes back".into(),
                "Dates      To pre-fills from From on focus".into(),
                "File name  /docs/x.md: that path from the top, the fast search.".into(),
                "           x.md, docs or docs/x.md without the /: in any folder,".into(),
                "           slow on a large repository. Tab writes the /.".into(),
                "           Case does not count; * and ? work".into(),
                "File opts  action filter + full-history checkbox when a file is set".into(),
                "           Tab / ↓ from the last field: the action (←/→ change".into(),
                "           it), then the checkbox (Space), then the buttons".into(),
                "           On a large repository a file search takes seconds: it".into(),
                "           runs beside ghh and shows its matches as git finds them".into(),
                "           (n / N walk them, z waits for the end). Esc in the list".into(),
                "           stops it and keeps what was found".into(),
                "           The file found is picked in the Files column of the".into(),
                "           commit under the cursor; All files shows the rest".into(),
                "Code       the commits that add or remove the text (git log -S);".into(),
                "           not those that only move it inside a file, and no".into(),
                "           merges. Plain text: OR and * are part of it. The diff".into(),
                "           marks the text, ] and [ go through its places".into(),
                "           On a large repository it runs beside ghh and can take".into(),
                "           minutes; a file, an author or a date makes it faster".into(),
                "Scope      in a merge view (Enter on a merge) the search looks at".into(),
                "           the commits of that view only; the title says so.".into(),
                "           Each view has its own search: a merge view starts with".into(),
                "           the one of the list outside; leaving it brings back".into(),
                "           that list's inputs, matches and z filter".into(),
                "           Everywhere else: the whole repository".into(),
                "── Fields ──".into(),
            ];
            // Field matching rules come from hint_for — the same text the
            // popup's bottom line shows, so help can't drift from it.
            use crate::app::SearchField as F;
            for field in [
                F::Quick,
                F::Hash,
                F::Message,
                F::Author,
                F::DateFrom,
                F::File,
                F::Code,
                F::Branch,
                F::Tag,
            ] {
                let rules = crate::ui::popups::search::hint_for(field)
                    .trim_start_matches("Ctrl+U: clear field. ");
                let label = match field {
                    F::Quick => "Quick",
                    F::DateFrom => "Date",
                    F::File => "File",
                    F::Code => "Code",
                    other => other.label(),
                };
                lines.push(format!("{label:<10} {rules}"));
            }
            lines
        }
        Mode::Squash => vec![
            "── Pick ──".into(),
            "j/k, ↑/↓   navigate commits".into(),
            "PgUp/PgDn  page (also P / p); g / G first / last".into(),
            "Space      mark/unmark commit for squash".into(),
            "           B at the start of a row = kept, S = squashed into it".into(),
            "v          show / hide the diff pane".into(),
            "── Message editor ──".into(),
            "Enter      continue to squash message".into(),
            "           the editor opens in view mode: Enter executes the".into(),
            "           selected button, Tab switches Save / Cancel, i edits".into(),
            "           (then Enter adds a line, Ctrl+Shift+Enter or Ctrl+S saves)".into(),
            "── Other ──".into(),
            "Esc        cancel squash mode".into(),
            "h / ?      open help; / in it finds an action or a key".into(),
            "q          quit".into(),
        ],
        Mode::Stash => vec![
            "── Move around ──".into(),
            "j/k, ↑/↓   select stash; with the focus on the files: pick a".into(),
            "           file (only its changes are shown; All files:".into(),
            "           everything); on the changes: scroll them".into(),
            "g / G      first / last (stash, file or line)".into(),
            "Tab        focus: stash list / files / changes (Shift+Tab".into(),
            "           the other way)".into(),
            "PgUp/PgDn  page the pane that has the focus".into(),
            "mouse      a click selects a stash, a double click asks to pop it".into(),
            "           (as p); a click on a file shows only its changes;".into(),
            "           the wheel moves or scrolls;".into(),
            "           drag a border between panes to resize; saved on quit".into(),
            "           drag selects text in a pane (double click on text: a".into(),
            "           word), Ctrl+C copies it; a key or the wheel drops it".into(),
            "y          copy the name of the stash (stash@{n})".into(),
            ".          the menu of the stash, also by a right click on it:".into(),
            "           copy the name, the details or the diff, apply, pop, new".into(),
            "           stash, drop (asks). On the Details pane: copy the".into(),
            "           details. On the diff or a file: copy the diff, or the".into(),
            "           part of one file".into(),
            "/          in the diff pane: find a text in the diff (Ctrl+F from any".into(),
            "           pane); it is marked as it is typed. Enter keeps it, Esc".into(),
            "           goes back. n / N there: next / previous match (] / [ from".into(),
            "           any pane); z: only the lines with a match, or all again;".into(),
            "           Z or Esc drops the search. Small letters find either case.".into(),
            "           In the files pane / finds a file by its path, with the same".into(),
            "           n / N, z (only the files found) and Z. . or a right click on".into(),
            "           a file or in the diff: its menu (copy the path, the file's".into(),
            "           history, copy the diff, open in $EDITOR, the search)".into(),
            ":          in the diff pane: go to a line of the file shown".into(),
            "~          diff: wrap long lines, or cut them at the border".into(),
            "#          diff: hide / show the line numbers (before, after)".into(),
            "           A darker ground in a red and a green line: the words".into(),
            "           that changed (on / off in the menu of the diff)".into(),
            "Shift+←/→  diff: sideways while long lines are cut (also ( and ),".into(),
            "           the wheel with Shift); ^ / $: start / end of the line".into(),
            "── Stash ──".into(),
            "a          apply to working tree (stash is kept). U takes its".into(),
            "           changes out again, unless a file was changed since".into(),
            "p          pop: apply, then remove from stash list. U puts the".into(),
            "           stash back; the files keep what the pop wrote".into(),
            "d          drop: delete without applying".into(),
            "W          new stash of the uncommitted changes: asks for a name".into(),
            "           and what to take, as in staging".into(),
            "── Views ──".into(),
            "1…6 ←→     views: 1 commit list, 2 branches, 3 tags, 4 staging,".into(),
            "           6 reflog".into(),
            "b t s      branches / tags / staging".into(),
            "i u o      repositories / undo list / options; U undoes".into(),
            "-          switch to the branch checked out before".into(),
            "── Other ──".into(),
            "r          reload stash list".into(),
            "Esc, Bksp  back to commit list".into(),
            "h / ?      open help; / in it finds an action or a key".into(),
            "q          quit".into(),
        ],
        Mode::Options => vec![
            "── Move around ──".into(),
            "j/k, ↑/↓   select a setting or a group heading".into(),
            "PgUp/PgDn  a page (also P / p); g / G first / last".into(),
            "/          filter: words of a setting's name, key or text;".into(),
            "           finds settings in folded groups too. Esc clears".into(),
            "Enter      on a group heading: fold / unfold (also Space).".into(),
            "           Layout (sizes, panes) is folded at first".into(),
            "mouse      click selects, double click = Enter, wheel moves;".into(),
            "           drag selects text (double click outside the lines:".into(),
            "           a word), Ctrl+C copies it".into(),
            "y          copy the description: the text of the About pane".into(),
            ".          the menu, also by a right click: copy the selected".into(),
            "           text, copy the description".into(),
            "── Change a setting ──".into(),
            "Space      yes / no: the other; one of several: the next;".into(),
            "           a number: one up".into(),
            "Enter      change it as Space does; a number or a text: type it".into(),
            "           (Enter sets, Esc leaves it), a number is kept in its range".into(),
            "+ / -      next / previous value, a number one up / down".into(),
            "           (- is not the previous branch in this view)".into(),
            "d          back to the default; on the Layout heading: every".into(),
            "           size and pane".into(),
            "R          restore default settings: every setting of this".into(),
            "           repository (asks first, lists what changes); also".into(),
            "           the button in the pane under the list: Tab (or j".into(),
            "           past the last line) and Enter, or a click".into(),
            "           A change is used at once (About says when only the".into(),
            "           next start takes it) and written at once, into the".into(),
            "           settings file of this repository".into(),
            "locked     set in `overrides` of the settings file: it wins over".into(),
            "           every change, so it is changed in that file".into(),
            "── Other ghh, other editors ──".into(),
            "           A settings file changed by another ghh or by hand is".into(),
            "           read again within two seconds; what it changed is used".into(),
            "           here too, the status line names it. r reads it now".into(),
            "── About pane ──".into(),
            "           beside the list: what the setting means, what it takes,".into(),
            "           its default and which file its value comes from".into(),
            "v          hide / show it; remembered, also after a restart".into(),
            "           drag the border between the two to resize".into(),
            "── Views ──".into(),
            "1…6 ←→     views; this one is o, the last of the first line".into(),
            "b t s S u  branches / tags / staging / stashes / undo list".into(),
            "           The settings `menu.options`, `menu.undo` and".into(),
            "           `menu.reflog` (group Looks) take Options, Undo and".into(),
            "           Reflog out of the first line; their keys still open them".into(),
            "── Other ──".into(),
            "Esc, Bksp  clear the filter; then back to the commit list".into(),
            "h / ?      open help; / in it finds an action or a key".into(),
            "q          quit".into(),
        ],
        Mode::Reflog => vec![
            "── Move around ──".into(),
            "j/k, ↑/↓   select an entry: where the ref was put, newest first.".into(),
            "           With the focus on the files: pick a file; on the".into(),
            "           changes: scroll them".into(),
            "PgUp/PgDn  a page (also P / p); g / G first / last".into(),
            "Enter      into the files of the entry, then into its changes".into(),
            "Tab        focus: list / files / changes (Shift+Tab back)".into(),
            "mouse      a click selects, a double click on an entry = Enter,".into(),
            "           the right button opens the menu of the entry (on the".into(),
            "           Details pane: copy the details); the wheel moves or".into(),
            "           scrolls; drag a border to resize".into(),
            "           drag selects text in a pane (double click on text: a".into(),
            "           word), Ctrl+C copies it; a key or the wheel drops it".into(),
            "── What is shown ──".into(),
            "*          in front of an entry: no branch, tag or stash has".into(),
            "           its commit any more, only the reflog keeps it".into(),
            "           (git removes such an entry after about 30 days)".into(),
            "O          only those entries, or all again".into(),
            "N          the reflog of the next ref: HEAD (every checkout,".into(),
            "           commit, reset, rebase done here), the checked-out".into(),
            "           branch, the branch last selected in view 2, the stash".into(),
            "d          the changes pane shows what the entry changed (the".into(),
            "           commit before against its own: an amend, a whole".into(),
            "           rebase, a pull, a reset as one diff), or the changes".into(),
            "           of the commit of the entry".into(),
            "v          hide / show the files and changes beside the list;".into(),
            "           remembered, also after a restart. d shows them again".into(),
            "/          filter: words of the kind, the text, the subject, the".into(),
            "           date or the hash. Esc clears. In the files: find a".into(),
            "           file; in the changes: find in the diff (n / N, z, Z)".into(),
            ":          in the changes: go to a line".into(),
            "~ # ( )    wrap lines, line numbers, sideways in the changes".into(),
            "── On the entry ──".into(),
            "B          new branch at the commit of the entry".into(),
            "T          new tag there".into(),
            "c          cherry-pick the commit into the checked-out branch".into(),
            "y          copy the full hash".into(),
            ".          menu: the above, and: make the branch a checkout".into(),
            "           left again (when it was deleted since), switch to".into(),
            "           the commit (detached), show it in the commit list,".into(),
            "           copy HEAD@{n}, put the checked-out branch back to".into(),
            "           the entry (DANGER, asks first; uncommitted changes".into(),
            "           stay, git refuses when one is in the way; U undoes)".into(),
            "── Views ──".into(),
            "1…5 ←→     views: 1 commit list, 2 branches, 3 tags, 4 staging,".into(),
            "           5 stashes; this one is 6".into(),
            "b t s S    branches / tags / staging / stashes".into(),
            "i u o      repositories / undo list / options; U undoes the newest".into(),
            "           change".into(),
            "-          switch to the branch checked out before".into(),
            "── Other ──".into(),
            "r          read the reflog again".into(),
            "Esc, Bksp  back: to the list, filter off, all entries, then to".into(),
            "           the commit list".into(),
            "h / ?      open help; / in it finds an action or a key".into(),
            "q          quit".into(),
        ],
        Mode::Repos => vec![
            "── Move around ──".into(),
            "j/k, ↑/↓   select a repository (the one opened last is on top,".into(),
            "           * marks the one that is open)".into(),
            "PgUp/PgDn  a page (also P / p); g / G first / last".into(),
            "/          filter: words of the name or the path. Esc clears".into(),
            "mouse      click selects and gives the pane the keys, double".into(),
            "           click on a row = Enter, wheel moves what is under".into(),
            "           it; drag a border to resize (kept for this view)".into(),
            "── Beside the list ──".into(),
            "           the last 30 commits of what is checked out in the".into(),
            "           repository under the cursor; under them the files".into(),
            "           and the changes of one commit; at the bottom the".into(),
            "           details of the repository. Read when the cursor rests".into(),
            "Tab        the keys go to the next pane: list, commits, files,".into(),
            "           changes (Shift+Tab back). j/k, PgUp/PgDn, g/G move".into(),
            "           in the pane that has them".into(),
            "v          hide / show the panes beside the list".into(),
            "/          in the commits: filter them (whole history of that".into(),
            "           repository). In the files: find a file. In the".into(),
            "           changes: find in the diff; n / N next / previous,".into(),
            "           z only the matches, Z drop the search".into(),
            ":          in the changes: go to a line".into(),
            "~ # ( )    wrap lines, line numbers, sideways in the changes".into(),
            "── Copy ──".into(),
            "y          copy the name of the repository".into(),
            ".          menu: copy name, path, branch, origin URL or all of".into(),
            "           the details; open, add, take off. In the commits".into(),
            "           pane: copy the hash or the subject of the commit,".into(),
            "           filter. In the files: copy the path (the full one".into(),
            "           is in that repository), open in the editor. In the".into(),
            "           changes: find, go to line, copy path:line. The right".into(),
            "           button opens the same menus, also on the Details".into(),
            "           pane".into(),
            "── Open, add, take off ──".into(),
            "Enter      open the repository in this ghh: the one that is".into(),
            "           open is closed as q closes it (settings, session and".into(),
            "           undo list saved), the other starts as `ghh <path>`".into(),
            "           does, where it was left. Refused while a fetch, a".into(),
            "           pull, a push or a staging job runs".into(),
            "A          add a repository by its path (~ is the home folder,".into(),
            "           any folder inside it will do): add and open, or add".into(),
            "           only".into(),
            "           Under the path: the folders it could go on with (git".into(),
            "           repositories green) and what is at it. Tab completes".into(),
            "           the path; with nothing to complete, the answers.".into(),
            "           A click on a folder puts it into the path".into(),
            "x          take the row off the list (asks first); the".into(),
            "           repository itself is not touched".into(),
            "           Started in a folder that is no repository, only repos".into(),
            "           list and the options open, until one is opened here".into(),
            "missing    the folder of the row is gone: x takes it off".into(),
            "           The list is every repository ghh was opened in, at".into(),
            "           most 100, kept in ghh-repos.json beside the settings".into(),
            "── Views ──".into(),
            "1…6 ←→     views; this one is i".into(),
            "b t s S    branches / tags / staging / stashes".into(),
            "u o        undo list / options".into(),
            "── Other ──".into(),
            "r          read the list again".into(),
            "Esc, Bksp  the keys back to the list; then clear the filter;".into(),
            "           then back to the commit list".into(),
            "h / ?      open help; / in it finds an action or a key".into(),
            "q          quit".into(),
        ],
        Mode::UndoList => vec![
            "── Move around ──".into(),
            "j/k, ↑/↓   select a recorded change (newest on top)".into(),
            "mouse      click selects, double click = Enter, wheel moves".into(),
            "           drag selects text in a pane (double click on text: a".into(),
            "           word), Ctrl+C copies it; a key or the wheel drops it".into(),
            "y          copy the line of the change".into(),
            ".          the menu of the change, also by a right click on it:".into(),
            "           copy the line, the details or the diff, undo, check".into(),
            "           again, forget, forget all (each asks as its key). On".into(),
            "           the Details pane: copy the details".into(),
            "── Undo ──".into(),
            "Enter      undo the selected change (asks first); any line,".into(),
            "           in any order — each is checked on its own".into(),
            "U          undo the newest change".into(),
            "x          forget the line without undoing (asks)".into(),
            "X          forget every line without undoing (asks, DANGER)".into(),
            "r          check every line against the repository again".into(),
            "           can undo / blocked: with the reason".into(),
            "           Details below: the steps of the undo and their".into(),
            "           git commands, what is not restored".into(),
            "── Changes pane ──".into(),
            "           beside the list: the changes set aside for a switch,".into(),
            "           or what differs between the two branches; the commit".into(),
            "           of a deleted or created branch or tag".into(),
            "v          hide / show it (hidden below 100 columns);".into(),
            "           remembered, also after a restart".into(),
            "Tab        focus: list / files / changes; j/k, PgUp/PgDn, p/P,".into(),
            "           g/G drive the pane that has the focus. On the".into(),
            "           files: pick one to see only its changes".into(),
            "mouse      wheel over the changes scrolls them; a click on a".into(),
            "           file shows only its changes; drag a border".into(),
            "           between panes to resize, saved on quit".into(),
            "/          in the diff pane: find a text in the diff (Ctrl+F from any".into(),
            "           pane); it is marked as it is typed. Enter keeps it, Esc".into(),
            "           goes back. n / N there: next / previous match (] / [ from".into(),
            "           any pane); z: only the lines with a match, or all again;".into(),
            "           Z or Esc drops the search. Small letters find either case.".into(),
            "           In the files pane / finds a file by its path, with the same".into(),
            "           n / N, z (only the files found) and Z. . or a right click on".into(),
            "           a file or in the diff: its menu (copy the path, the file's".into(),
            "           history, copy the diff, open in $EDITOR, the search)".into(),
            ":          in the diff pane: go to a line of the file shown".into(),
            "~          diff: wrap long lines, or cut them at the border".into(),
            "#          diff: hide / show the line numbers (before, after)".into(),
            "           A darker ground in a red and a green line: the words".into(),
            "           that changed (on / off in the menu of the diff)".into(),
            "Shift+←/→  diff: sideways while long lines are cut (also ( and ),".into(),
            "           the wheel with Shift); ^ / $: start / end of the line".into(),
            "── Views ──".into(),
            "1…6 ←→     views; this one is u".into(),
            "b t s S    branches / tags / staging / stashes".into(),
            "i o        repositories / options".into(),
            "-          switch to the branch checked out before".into(),
            "── Other ──".into(),
            "Esc, Bksp  changes: back to the list; list: the commit list".into(),
            "h / ?      open help; / in it finds an action or a key".into(),
            "q          quit".into(),
        ],
        Mode::Conflict => vec![
            "── What is on screen ──".into(),
            "ours       left: what the branch has that you are on; in a rebase".into(),
            "           the branch your commits are put on".into(),
            "theirs     right: what comes in; in a rebase your own commit".into(),
            "result     below: the file as it is on disk. A conflict without a".into(),
            "           choice keeps git's markers. Under 120 columns all is in".into(),
            "           one pane, the sides under each other; same keys".into(),
            "── Choose ──".into(),
            "← / →      ours / theirs: the side Space is about (also Tab)".into(),
            "Space      take the side, or leave it out again. Both can be".into(),
            "           taken: they stand in the order you took them".into(),
            "Enter      edit the result of this conflict as text. Nothing".into(),
            "           taken yet: starts with both sides. Saved empty: neither".into(),
            "           side stays. Only this conflict; the rest of the file".into(),
            "           in your editor (. menu)".into(),
            "U          take back the last change made here, one by one. It".into(),
            "           is not in the undo list".into(),
            ".          menu: what each side changed, the result against a".into(),
            "           side, the commits behind a side, open in $EDITOR, a".into(),
            "           whole side, start over (the last two ask first)".into(),
            "── Move around ──".into(),
            "j/k, ↑/↓   next / previous conflict (also J / K)".into(),
            "g / G      first / last conflict".into(),
            "PgUp/PgDn  scroll by page (also P / p); the panes go together".into(),
            "Shift+←/→  sideways (also ( and ))".into(),
            "mouse      a click chooses conflict and side, a double click".into(),
            "           takes the side (on the result: edits it); wheel".into(),
            "           scrolls; right click: the menu".into(),
            "── Other ──".into(),
            "Esc, Bksp  back to staging; every choice is in the file already.".into(),
            "           No conflict left: asks to mark the file resolved, then".into(),
            "           opens the next one, after the last the question that".into(),
            "           continues the merge, rebase or pick".into(),
            "outside    a file changed by another program is read again,".into(),
            "           never written over".into(),
            "h / ?      open help; / in it finds an action or a key".into(),
            "q          quit".into(),
        ],
        Mode::Compare => vec![
            "── What is on screen ──".into(),
            "left       the commits only one side has; the title names both".into(),
            "           sides with their number, the one shown in brackets".into(),
            "right      the files that differ and the changes, of the whole".into(),
            "           comparison: from the first side to the second".into(),
            "bottom     what is compared, in words; how many files and lines;".into(),
            "           the two sides; the last commit both have".into(),
            "── Compare ──".into(),
            "Enter      on a commit: the changes of this commit only, then of".into(),
            "           the one under the cursor; again (or Esc): of all".into(),
            "← / →      the commits of the other side (also a click on its name);".into(),
            "           each side keeps its cursor".into(),
            "I          swap the two sides: what was added is then removed".into(),
            ".          menu: the two ways to compare, what else the keys do.".into(),
            "           Only what it did since they parted (branches, tags) or".into(),
            "           all that differs, as they are now (two commits)".into(),
            "r          read again, where the branches are now".into(),
            "y          copy the hash of the commit".into(),
            "── Move around ──".into(),
            "j/k, ↑/↓   select a commit, pick a file, scroll the changes:".into(),
            "           the pane that has the focus".into(),
            "PgUp/PgDn  page it (also P / p); g / G first / last".into(),
            "Tab        focus: commits / files / changes (Shift+Tab back)".into(),
            "/          commits: filter them; files: find one; changes: find a".into(),
            "           text. n / N, z and Z as in every diff".into(),
            ":          in the changes: go to a line of the file shown".into(),
            "~ #        wrap long lines; hide / show the line numbers".into(),
            "Shift+←/→  the changes sideways while long lines are cut".into(),
            "mouse      double click on a commit is Enter; wheel scrolls; drag".into(),
            "           a border between panes to resize, saved on quit".into(),
            "── Other ──".into(),
            "1…6        another view. The comparison stays: it is".into(),
            "           there again in the view it was opened from".into(),
            "b t s S    the views branches, tags, staging, stashes".into(),
            "u o i      the views undo, options, repositories".into(),
            "Esc, Bksp  to the commits, the filter off, all changes, then back".into(),
            "           to the view it was opened from".into(),
            "h / ?      open help; / in it finds an action or a key".into(),
            "q          quit".into(),
            "           A very large patch is read to its first 8 MB; the".into(),
            "           numbers at the bottom are always of all of it".into(),
        ],
        Mode::Refs => vec![
            "── Move around ──".into(),
            "j/k, ↑/↓   select a ref; with the focus on the commits: select".into(),
            "           a commit; on the files: pick one to see only its".into(),
            "           changes; on the changes: scroll them".into(),
            "PgUp/PgDn  page the pane that has the focus (also P / p);".into(),
            "           g / G first / last".into(),
            "           the commits pane: the newest 500 of the ref".into(),
            "Tab        focus: list / commits of the ref / files and".into(),
            "           changes of the selected commit (Shift+Tab the".into(),
            "           other way)".into(),
            "v          hide / show commits and changes (hidden below 100".into(),
            "           columns); local, remote and tags each remember".into(),
            "           their own, also after a restart".into(),
            "mouse      click selects a ref or a commit; a double click on a".into(),
            "           ref is Enter (switch); wheel moves or scrolls;".into(),
            "           drag a border between panes to resize, saved on quit".into(),
            "           drag selects text in a pane (double click on text: a".into(),
            "           word), Ctrl+C copies it; a key or the wheel drops it".into(),
            "/          in the diff pane: find a text in the diff (Ctrl+F from any".into(),
            "           pane); it is marked as it is typed. Enter keeps it, Esc".into(),
            "           goes back. n / N there: next / previous match (] / [ from".into(),
            "           any pane); z: only the lines with a match, or all again;".into(),
            "           Z or Esc drops the search. Small letters find either case.".into(),
            "           In the files pane / finds a file by its path, with the same".into(),
            "           n / N, z (only the files found) and Z. . or a right click on".into(),
            "           a file or in the diff: its menu (copy the path, the file's".into(),
            "           history, copy the diff, open in $EDITOR, the search)".into(),
            ":          in the diff pane: go to a line of the file shown".into(),
            "~          diff: wrap long lines, or cut them at the border".into(),
            "#          diff: hide / show the line numbers (before, after)".into(),
            "           A darker ground in a red and a green line: the words".into(),
            "           that changed (on / off in the menu of the diff)".into(),
            "Shift+←/→  diff: sideways while long lines are cut (also ( and ),".into(),
            "           the wheel with Shift); Shift+Home / $: start / end".into(),
            "── Switch ──".into(),
            "Enter      switch to the branch; a remote branch proposes a".into(),
            "           local one; a tag is checked out detached".into(),
            "           uncommitted changes: asks (stash / take / discard)".into(),
            "-          switch to the branch checked out before".into(),
            "── Merge, rebase ──".into(),
            "M          bring the branch you are on and the selected branch or".into(),
            "           tag together: asks rebase or merge and says what each".into(),
            "           does. Only the branch you are on changes; the main".into(),
            "           branch is never rebased. Uncommitted changes are".into(),
            "           stashed and put back. U undoes it".into(),
            "           a conflict: resolve, mark in staging (4, Space), then".into(),
            "           M here or F in any view: continue or abort".into(),
            "── Cherry-pick ──".into(),
            "c          cherry-pick the commit selected in the commits pane".into(),
            "           (Tab goes there) into the checked-out branch. Asks".into(),
            "           first; uncommitted changes are stashed and put".into(),
            "           back. Not a merge commit. U undoes the pick".into(),
            "           a conflict stops it without losing anything: resolve".into(),
            "           in your editor, mark resolved in staging (4, Space),".into(),
            "           then c in any view: continue — or cancel, back to".into(),
            "           exactly before. The status line reminds until then".into(),
            ".          with the keys on the commits: the menu of that commit,".into(),
            "           also by a right click on it: copy the hash or the".into(),
            "           subject, its page in the browser, cherry-pick, filter".into(),
            "── Compare ──".into(),
            ".          the menu, section compare: the selected branch or tag with".into(),
            "           the branch you are on, or with the uncommitted changes".into(),
            "|          compare two: mark this branch, tag or commit (◆), then |".into(),
            "           on another, in any of these lists or the commit list. On".into(),
            "           the marked one: unmark. While one is marked the menu has".into(),
            "           only what is about it".into(),
            "── Create, rename, delete ──".into(),
            "B          new branch at the selected ref".into(),
            "T          new tag at the selected ref (lightweight or annotated)".into(),
            "           in the name popups: ↑ / ↓ walk the names you typed".into(),
            "           before (typing first: only those that match), Tab".into(),
            "           completes, Ctrl+X forgets the one shown, Esc gives your".into(),
            "           text back. The options: Tab, or Ctrl+↑ / Ctrl+↓".into(),
            "           Suggestions under the name: the shortest match first;".into(),
            "           a click on one takes it, a click on ... shows more".into(),
            "           In the name: Shift+←/→ (Home, End; Ctrl: by word) or a".into(),
            "           drag selects, Ctrl+C copies it, Ctrl+X cuts it, typing".into(),
            "           replaces it; a double click selects the whole name;".into(),
            "           a right click: the menu, copy the selection or paste".into(),
            "R          rename the local branch or the tag".into(),
            "d          delete the local branch (asks; DANGER when commits".into(),
            "           exist only on it) or the local tag (asks)".into(),
            "^          set what the local branch tracks".into(),
            "── Remote ──".into(),
            "f          fetch all remotes, pruning what is gone there".into(),
            "F          pull into the checked-out branch (every view): fetch,".into(),
            "           then fast-forward; uncommitted changes are kept".into(),
            "w          push the local branch or the tag (asks). Refused by git".into(),
            "           because the remote has other commits: ghh asks whether".into(),
            "           to force-push — DANGER, No preselected, the commits the".into(),
            "           remote would lose listed; pushed only while the remote".into(),
            "           is still at the commit shown. U puts the old one back.".into(),
            "           Not offered for the main branch and for tags unless".into(),
            "           the settings allow it (Options, group Remote).".into(),
            "           A push that creates the branch or tag on the remote:".into(),
            "           U deletes it there again (DANGER, asks).".into(),
            "           A branch that tracks a remote branch of another name".into(),
            "           (probe tracking origin/main): asks where to push, its".into(),
            "           own name first; into the main branch is DANGER".into(),
            "X          delete the branch or tag on the remote (DANGER, asks)".into(),
            "           network commands run in the background; the status".into(),
            "           line names the one running".into(),
            "── Undo ──".into(),
            "U          undo the last change of a branch (asks first)".into(),
            "u          the undo list: any change, in any order".into(),
            "── Filter and sort ──".into(),
            "/          filter: every word in name, author or subject".into(),
            "           Enter keeps it, Esc clears it".into(),
            "           in the filter and in the name of a popup: ←/→,".into(),
            "           Home/End, Ctrl+←/→ by word, Backspace/Delete at the".into(),
            "           cursor, Ctrl+U clears, Ctrl+V pastes".into(),
            "/          with the focus on the commits: filter the commits of".into(),
            "           the ref — every word in subject or author, or the".into(),
            "           start of the hash. It looks through the whole history".into(),
            "           and shows the newest 500 that match; the title of the".into(),
            "           pane says how many. Enter keeps it, Esc clears it".into(),
            "O          sort: updated / name / recently checked out".into(),
            "Space      pin the branch or tag to the top of its list, or unpin".into(),
            "           it (marked ●). The main branch is always on top".into(),
            "markers    before the name: * the branch you are on, - the one".into(),
            "           you were on before (the key - goes back to it), w".into(),
            "           checked out in another worktree, ● pinned".into(),
            "Upstream   column: = in step; ↑2 ↓1 two to push, one to pull;".into(),
            "           gone = deleted on the remote; none = tracks nothing;".into(),
            "           yellow = it tracks a branch of another name".into(),
            "Merged     column: is all of it in the main branch? yes; no +27 =".into(),
            "           27 of its commits are not there (marked + in the".into(),
            "           commits pane); main = the main branch itself. The".into(),
            "           Details pane says it in a sentence".into(),
            "In main    tags, the same column: is the tagged commit in the".into(),
            "           main branch?".into(),
            "Remote     tags: is the tag on the remote? yes; no (w pushes".into(),
            "           it); differs = another commit there; ? = no answer.".into(),
            "           Asked beside the UI when the tags are shown; r, a".into(),
            "           fetch and a push ask again. Setting".into(),
            "           tags_remote_check: false = only r asks".into(),
            "y          copy the name".into(),
            ".          with the keys on the list: the menu of the ref, also".into(),
            "           by a right click on it: copy the name or the details,".into(),
            "           its page in the browser (with a new pull request, or".into(),
            "           only the web address),".into(),
            "           pin, switch, new branch / tag, rename, upstream, push,".into(),
            "           delete, delete on the remote (what the kind of ref".into(),
            "           has; each asks as its key does). On the Details".into(),
            "           pane: copy the details".into(),
            "── Views ──".into(),
            "2 b        branches; pressed here: the other of local / remote,".into(),
            "           also a click on its name in the title of the list".into(),
            "3          tags".into(),
            "1 4 5 6    commit list / staging / stashes / reflog".into(),
            "b t s S    branches / tags / staging / stashes, as in every view".into(),
            "i u o      repositories / undo list / options".into(),
            "←→         previous / next view; a click on the first line too".into(),
            "> / <      more / earlier key hints on the first line; they are".into(),
            "           those of the pane that has the focus (Tab)".into(),
            "── Other ──".into(),
            "r          reload the lists".into(),
            "           * checked out, - the branch before it, w checked out".into(),
            "           in another worktree".into(),
            "           + in the commits: not in the main branch".into(),
            "Esc, Bksp  back: from the commits first their filter off, then".into(),
            "           to the list; there the filter off, then out".into(),
            "h / ?      open help; / in it finds an action or a key".into(),
            "q          quit".into(),
        ],
        Mode::Move => vec![
            "── Move ──".into(),
            "j/k, ↑/↓   move the commit down / up (preview only)".into(),
            "Enter      apply: asks to confirm, then rewrites history".into(),
            "Esc        cancel, nothing changed".into(),
            "Conflict   rebase stays in progress: fix + stage files,".into(),
            "           then E to continue or abort".into(),
            "── Other ──".into(),
            "v          show / hide the diff pane".into(),
            "h / ?      open help; / in it finds an action or a key".into(),
            "q          quit".into(),
        ],
        Mode::Edit => vec![
            "── Fields ──".into(),
            "Tab, ↑/↓   move between fields".into(),
            "Message field is read-only preview".into(),
            "Ctrl+V     paste field text".into(),
            "── Message editor ──".into(),
            "Enter      open message editor or save other field changes".into(),
            "Alt+Enter  also opens message editor".into(),
            "           in the editor: Enter adds a line, Ctrl+Shift+Enter or".into(),
            "           Ctrl+S executes the selected button, Tab switches".into(),
            "           Save / Cancel, Esc view mode".into(),
            "           view mode: cc (or dd) cuts the line, yy copies it,".into(),
            "           p / P paste below / above, Alt+↑↓ (Alt+j/k) move it".into(),
            "── Other ──".into(),
            "Esc        cancel edit".into(),
            "q          quit app".into(),
        ],
        // The same editor without the history of messages; Tab is text.
        Mode::EditConflict => {
            let lines = view_help_lines(&Mode::EditCommitMessage, with_diff);
            let history = lines.iter().position(|line| line.starts_with("── Earlier"));
            let after = lines.iter().position(|line| line.starts_with("Esc        cancel"));
            let mut lines: Vec<String> = (lines.into_iter().enumerate())
                .filter(|(n, _)| Some(*n) < history || Some(*n) >= after)
                .map(|(_, line)| line)
                .collect();
            if let Some(tab) = lines.iter_mut().find(|line| line.starts_with("Tab ")) {
                *tab = "Shift+Tab  switch Save / Cancel; Tab is a tab".into();
            }
            lines
        }
        Mode::EditCommitMessage | Mode::EditCommitField | Mode::SquashMessage => [
            "── Edit mode [INSERT] ──",
            "typing     text; Enter adds a line",
            "Ctrl+Shift+Enter, Ctrl+S   execute the selected button",
            "Tab        switch Save / Cancel",
            "Ctrl+V     paste from the clipboard, line breaks kept",
            "←→↑↓       move; Home / End: line start / end;",
            "           Ctrl+Home / Ctrl+End: first / last line",
            "Shift+←/→  select from the cursor (with ↑ ↓ Home End too; with",
            "           Ctrl and ←→: by word). Ctrl+A: the whole text",
            "Ctrl+C     copy the selection to the clipboard; nothing",
            "           selected: the whole text. It does not quit here",
            "Ctrl+X     cut the selection. Typing, Ctrl+V, Backspace or",
            "           Delete replace it / take it out",
            "right click   the menu: copy the selection, copy the whole",
            "           text, paste",
            "Ctrl+Z     undo the last edit, a typed word at a time",
            "Ctrl+Shift+Z, Ctrl+Y   redo what was undone",
            "Esc        drops a selection; else to view mode",
            "F1         this help; / in it finds an action or a key",
            "── View mode [VIEW ONLY] ──",
            "Enter      execute the selected button (Ctrl+S too)",
            "Tab        switch Save / Cancel",
            "i          edit at the cursor",
            "a / A      edit after the cursor / at the end of the line",
            "o / O      new line below / above, and edit",
            "h j k l    move (arrows too); 0 / $: line start / end",
            "x, Delete  delete the character",
            "v          select: from the cursor's character, the moves grow",
            "           it (Shift with the arrows too); y copies it, d or x",
            "           cuts it, v or Esc drops it. Ctrl+A: the whole text",
            "Ctrl+C     copy the selection, or the whole text",
            "u, Ctrl+Z  undo the last edit",
            "Ctrl+R     redo what was undone (Ctrl+Shift+Z, Ctrl+Y too)",
            "cc, dd     cut the line: removed, kept for paste, and copied",
            "           to the clipboard",
            "yy         copy the line, to the clipboard too",
            "p / P      paste the kept line below / above this line",
            "Alt+↓ / Alt+↑   move the line down / up (also Alt+j / Alt+k)",
            "── Earlier messages ──",
            "Alt+p / Alt+n   the older / newer message you committed with",
            "           (the whole message; the title says which of how many).",
            "           With text typed: only messages that have the words of",
            "           the cursor's line. Alt+n past the newest: your text back",
            "↑ / ↓      earlier messages too, in an empty one, for as long as you",
            "           only press them. Any other key (a letter, →, End)",
            "           keeps the message shown; then they move the cursor",
            "Tab        edit mode, cursor at the end of the first line:",
            "           complete to an earlier message whose subject starts",
            "           with what is typed — subject and body (a body you",
            "           wrote yourself stays, then only the subject comes);",
            "           Tab again: the next one. Nothing to complete: Tab",
            "           switches Save / Cancel, as always",
            "mouse      a click on a suggestion: as Tab on that one; a click",
            "           on ... : the next suggestions (the shortest is first)",
            "           in the text: a click puts the cursor there, a drag",
            "           selects (Shift with a click: up to there); a second",
            "           click on the same place: the word, a third: the line,",
            "           a fourth: all of it",
            "Esc        cancel; asks first when the text changed",
            "? , F1     this help; / in it finds an action or a key",
            "── Notes ──",
            "           The kept line lives while the editor is open: p works",
            "           without a clipboard. Ctrl+V pastes the clipboard.",
            "           Save changes nothing yet: the commit, edit or squash",
            "           asks in its own confirm popup afterwards; edit and",
            "           squash open on No (DANGER): y, or ← and Enter.",
            "           A click on a button executes it; a click outside the",
            "           popup is Esc. The wheel moves the cursor a line.",
        ]
        .map(String::from)
        .to_vec(),
        Mode::Confirm(..) => vec![
            "←→, Tab     switch Yes / No".into(),
            "Enter      confirm selected choice (a DANGER question opens on No)".into(),
            "y / n      quick confirm / cancel".into(),
            "Esc        cancel".into(),
            "h / ?      open help; / in it finds an action or a key".into(),
        ],
        Mode::Debugger => vec![
            "── Move around ──".into(),
            "j/k, ↑/↓   scroll the log".into(),
            "PgUp/PgDn  page (also P / p)".into(),
            "g / G      oldest / newest event".into(),
            "── The events ──".into(),
            "/          only the events with all words typed, also of their kind:".into(),
            "           key, typed, click, screen, status, load, action, info,".into(),
            "           warning, error; slow: 100 ms and more. Enter keeps it".into(),
            "y          copy the events listed, a line each".into(),
            "w          save the events listed to a file; Tab completes a folder".into(),
            "c          clear the log (the log file keeps its lines)".into(),
            ".          the menu, also by a right click: find, copy, save, clear".into(),
            "mouse      wheel scrolls; drag selects text, Ctrl+C copies it".into(),
            "── Other ──".into(),
            "F12        close the log (also Ctrl+J / Ctrl+Shift+J)".into(),
            "Esc, Bksp  the filter off, then close the log".into(),
            "h / ?      open help; / in it finds an action or a key".into(),
            "q          quit".into(),
        ],
        _ => vec!["Enter, Esc  close help".into()],
    }
}
/// Where `lines` plus `pages` pages take the help text from `current`,
/// kept between the first line and `help_max_scroll`.
fn help_scroll_target(
    current: usize,
    line_count: usize,
    popup: ratatui::layout::Rect,
    lines: isize,
    pages: isize,
) -> usize {
    use crate::app::layout::{help_max_scroll, help_text_pane, pane_page_step};
    let page = pane_page_step(help_text_pane(popup)) as isize;
    current
        .saturating_add_signed(lines.saturating_add(pages.saturating_mul(page)))
        .min(help_max_scroll(line_count, popup))
}

#[cfg(test)]
mod tests {
    use super::help_scroll_target;
    use crate::app::layout::help_popup_rect_in;
    use ratatui::layout::Rect;

    #[test]
    fn help_scroll_stops_at_first_and_last_line() {
        // 80x24: popup 22 rows, 18 of them text; 50 lines -> last start is 32.
        let popup = help_popup_rect_in(50, Rect::new(0, 0, 80, 24));
        assert_eq!(help_scroll_target(0, 50, popup, 1, 0), 1);
        assert_eq!(help_scroll_target(0, 50, popup, -1, 0), 0, "stops at top");
        assert_eq!(
            help_scroll_target(0, 50, popup, 0, 1),
            17,
            "page = rows - 1"
        );
        assert_eq!(help_scroll_target(30, 50, popup, 0, 1), 32, "stops at end");
        assert_eq!(help_scroll_target(5, 50, popup, isize::MAX, 0), 32, "G");
        assert_eq!(help_scroll_target(5, 50, popup, isize::MIN, 0), 0, "g");
    }

    /// Every help longer than a handful of lines is cut into sections: it
    /// opens with a divider, and no divider is left without lines under it.
    #[test]
    fn longer_helps_are_cut_into_sections() {
        use crate::app::App;
        use crate::app::models::Mode;
        let dir = std::env::temp_dir().join(format!("ghh-help-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(dir.clone(), true);
        // Nothing is left behind in the temp folder: the app needs it
        // only to start.
        let _ = std::fs::remove_dir(&dir);
        let divider = |line: &String| line.starts_with('─');
        for mode in [
            Mode::Normal,
            Mode::Staging,
            Mode::Search,
            Mode::Squash,
            Mode::Stash,
            Mode::UndoList,
            Mode::Options,
            Mode::Repos,
            Mode::Reflog,
            Mode::Compare,
            Mode::Conflict,
            Mode::EditConflict,
            Mode::Refs,
            Mode::Edit,
            Mode::Move,
            Mode::SquashMessage,
            Mode::Debugger,
        ] {
            if !matches!(mode, Mode::Normal) {
                app.nav.push(mode);
            }
            let title = app.help_title();
            let lines = app.help_lines();
            let sections = lines.iter().filter(|line| divider(line)).count();
            if lines.len() <= 7 {
                assert_eq!(sections, 0, "{title}: too short for sections");
            } else {
                assert!(divider(&lines[0]), "{title}: opens with a divider");
                assert!(sections >= 2, "{title}: one section is no section");
                assert!(!divider(lines.last().unwrap()), "{title}: empty last");
                assert!(
                    !lines
                        .windows(2)
                        .any(|pair| divider(&pair[0]) && divider(&pair[1])),
                    "{title}: an empty section"
                );
            }
            if !matches!(app.mode(), Mode::Normal) {
                app.nav.pop();
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn help_that_fits_does_not_scroll() {
        let popup = help_popup_rect_in(5, Rect::new(0, 0, 80, 24));
        assert_eq!(help_scroll_target(0, 5, popup, 1, 1), 0);
    }
}

#[cfg(test)]
mod content_tests {
    use crate::app::App;
    use crate::app::features::commit_list::testing::{app_with, linear};
    use crate::app::models::{ConfirmAction, Mode};

    /// Every mode there is. The match makes a new mode a compile error
    /// here, so it cannot be left without a help.
    fn all_modes() -> Vec<Mode> {
        let modes = vec![
            Mode::Normal,
            Mode::Search,
            Mode::Edit,
            Mode::Staging,
            Mode::Squash,
            Mode::SquashMessage,
            Mode::Move,
            Mode::Stash,
            Mode::Refs,
            Mode::UndoList,
            Mode::Options,
            Mode::Repos,
            Mode::Reflog,
            Mode::Compare,
            Mode::Conflict,
            Mode::EditConflict,
            Mode::RefChoice,
            Mode::EditCommitMessage,
            Mode::EditCommitField,
            Mode::Debugger,
            Mode::Confirm(ConfirmAction::Quit, true),
        ];
        for mode in &modes {
            match mode {
                Mode::Normal
                | Mode::Search
                | Mode::Edit
                | Mode::Staging
                | Mode::Squash
                | Mode::SquashMessage
                | Mode::Move
                | Mode::Stash
                | Mode::Refs
                | Mode::UndoList
                | Mode::Options
                | Mode::Repos
                | Mode::Reflog
                | Mode::Compare
                | Mode::Conflict
                | Mode::EditConflict
                | Mode::RefChoice
                | Mode::EditCommitMessage
                | Mode::EditCommitField
                | Mode::Debugger
                | Mode::Confirm(..) => {}
            }
        }
        modes
    }

    /// The app in `mode`: the mode alone decides title and text of the help.
    fn app_in(mode: &Mode, name: &str) -> App {
        let mut app = app_with(linear(3), name);
        if !matches!(mode, Mode::Normal) {
            app.nav.push(mode.clone());
        }
        app
    }

    fn divider(line: &str) -> bool {
        line.starts_with('─')
    }

    /// The key column of a help line: what stands before the first run of
    /// two spaces. `None` for a divider and for a continuation line.
    fn key_of(line: &str) -> Option<&str> {
        if divider(line) || line.starts_with(' ') {
            return None;
        }
        Some(line.split("  ").next().unwrap_or(line).trim())
    }

    /// The first line that starts with `key` and a blank.
    fn line_of<'a>(lines: &'a [String], key: &str) -> &'a str {
        lines
            .iter()
            .find(|line| !divider(line) && line.starts_with(&format!("{key} ")))
            .unwrap_or_else(|| panic!("no help line for {key:?}"))
    }

    #[test]
    fn every_mode_has_a_title_and_text() {
        let mut titles = std::collections::HashMap::new();
        for mode in all_modes() {
            let app = app_in(&mode, "help-every-mode");
            let title = app.help_title();
            assert!(title.ends_with("Help"), "{mode:?}: {title:?}");
            let lines = app.help_lines();
            assert!(!lines.is_empty(), "{title}: no text");
            for line in &lines {
                assert!(!line.trim().is_empty(), "{title}: an empty line");
                assert_eq!(line.trim_end(), line, "{title}: trailing blanks");
            }
            titles.entry(title).or_insert_with(Vec::new).push(mode);
        }
        // One help for the three message editors; every other mode its own.
        for (title, modes) in titles {
            match title.as_str() {
                "Message Editor Help" => assert_eq!(modes.len(), 3),
                _ => assert_eq!(modes.len(), 1, "{title} is shared by {modes:?}"),
            }
        }
    }

    /// Every help longer than a handful of lines is cut into sections; a
    /// section has a name and lines under it. (All modes: the older test
    /// above leaves the editors of staging and of the edit form out.)
    #[test]
    fn every_longer_help_is_cut_into_named_sections() {
        for mode in all_modes() {
            let app = app_in(&mode, "help-sections");
            let (title, lines) = (app.help_title(), app.help_lines());
            let sections: Vec<&String> = lines.iter().filter(|line| divider(line)).collect();
            if lines.len() <= 7 {
                assert!(sections.is_empty(), "{title}: too short for sections");
                continue;
            }
            assert!(divider(&lines[0]), "{title}: opens with a section");
            assert!(sections.len() >= 2, "{title}: one section is no section");
            assert!(!divider(lines.last().unwrap()), "{title}: empty section");
            assert!(
                !lines.windows(2).any(|pair| divider(&pair[0]) && divider(&pair[1])),
                "{title}: an empty section"
            );
            let mut names = std::collections::HashSet::new();
            for section in sections {
                let name = section.trim_matches(|c| c == '─' || c == ' ');
                assert!(!name.is_empty(), "{title}: a section without a name");
                assert!(
                    section.starts_with("── ") && section.ends_with(" ──"),
                    "{title}: {section:?} is not drawn like the others"
                );
                assert!(names.insert(name), "{title}: section {name:?} twice");
            }
        }
    }

    /// Lines of the help of `mode` that are cut off at the right edge of
    /// the popup on a terminal of 120 columns (the popup takes 64 % of the
    /// width, the text is not wrapped).
    fn lines_cut_off(mode: &Mode) -> Vec<String> {
        use ratatui::layout::Rect;
        let app = app_in(mode, "help-width");
        let lines = app.help_lines();
        let popup =
            crate::app::layout::help_popup_rect_in(lines.len(), Rect::new(0, 0, 120, 40));
        // Two borders and the two blanks every line starts with.
        let room = usize::from(popup.width) - 4;
        lines
            .into_iter()
            .filter(|line| line.chars().count() > room)
            .collect()
    }

    #[test]
    fn help_lines_fit_the_popup_on_a_wide_terminal() {
        for mode in all_modes() {
            assert_eq!(lines_cut_off(&mode), Vec::<String>::new(), "{mode:?}");
        }
    }

    /// Wherever `h` / `?` open the help, the help says so; the editors,
    /// where letters are text, name F1.
    #[test]
    fn every_help_names_the_key_that_opens_it() {
        for mode in all_modes() {
            let app = app_in(&mode, "help-own-key");
            let text = app.help_lines().join("\n");
            match mode {
                Mode::EditCommitMessage | Mode::EditCommitField | Mode::EditConflict | Mode::SquashMessage => {
                    assert!(text.contains("F1         this help"), "{mode:?}");
                    assert!(text.contains("? , F1     this help"), "{mode:?}");
                }
                // No help is opened by key where a line of text is typed.
                Mode::Search | Mode::Edit | Mode::RefChoice => {
                    assert!(!text.contains("open help"), "{mode:?}");
                }
                _ => assert!(text.contains("h / ?      open help"), "{mode:?}"),
            }
        }
    }

    /// The commit list help names every key of the list, with what the key
    /// does today.
    #[test]
    fn commit_list_help_names_the_current_keys() {
        let mut app = app_with(linear(3), "help-list-keys");
        app.show_commit_diff = true;
        let lines = app.help_lines();
        for (key, says) in [
            ("j/k, ↑/↓", "navigate commits"),
            ("PgUp/PgDn", "P / p"),
            ("g / G", "top / bottom"),
            ("C-M-d/u", "halfway"),
            ("{ / }", "labeled commit"),
            ("[ / ]", "first parent / nearest child"),
            ("m", "jump to the merge"),
            ("M", "back to where a jump"),
            ("\\, S-Enter", "containing merge"),
            ("B / T", "new branch / new tag"),
            ("Enter", "drill into merge"),
            ("Esc, Bksp", "back to outer commit list"),
            ("Space", "collapse/expand"),
            ("/", "search commits"),
            ("n / N", "next / previous search match"),
            ("z", "only the search matches"),
            ("Z", "clear search"),
            ("v", "toggle diff pane"),
            ("Tab", "list/info/files/diff"),
            ("Esc", "focus back to the list"),
            ("l / L", "focused (gitk) / graph / simple"),
            ("O", "commit order"),
            (".", "context menu"),
            ("e", "edit selected commit"),
            ("E", "move commit"),
            ("C", "squash picker"),
            ("s", "staging (also Enter on row 0"),
            ("S", "stashes"),
            ("b / t", "branches / tags"),
            ("-", "branch checked out before"),
            ("U", "undo the last change"),
            ("u", "undo list"),
            ("o", "options"),
            ("1…6", "1 this list"),
            ("←→", "previous / next view"),
            ("f", "fetch"),
            ("F", "pull"),
            ("w", "push the current branch up to the selected commit"),
            ("r, F5", "reload the list"),
            ("h / ?", "open help"),
            ("Ctrl+L", "repaint"),
            ("q", "quit"),
        ] {
            let line = line_of(&lines, key);
            assert!(line.contains(says), "{key:?} should say {says:?}: {line:?}");
        }
    }

    /// The debug log opens from everywhere: the help of each view says so.
    #[test]
    fn help_of_the_views_names_the_debug_log() {
        for mode in [Mode::Normal, Mode::Staging, Mode::Refs, Mode::Options] {
            let app = app_in(&mode, "help-debug-log");
            assert!(line_of(&app.help_lines(), "F12").contains("debug log"), "{mode:?}");
        }
    }

    /// Keys that changed their meaning must not come back with the old one:
    /// `F` cleared the search (now `Z`), `f` filtered (now `z`), `p` was
    /// the previous match (now `N`), `b` went back from `m` (now `M`) and
    /// `M` opened the merge view (now `\`).
    #[test]
    fn commit_list_help_has_no_stale_keys() {
        let mut app = app_with(linear(3), "help-list-stale");
        app.show_commit_diff = true;
        let lines = app.help_lines();
        assert!(!line_of(&lines, "F").contains("search"));
        assert!(!line_of(&lines, "f").contains("filter"));
        assert!(!line_of(&lines, "M").contains("drill"));
        assert!(!line_of(&lines, "b / t").contains("back"));
        assert!(!lines.iter().any(|line| key_of(line) == Some("p")));
        assert!(!lines.iter().any(|line| key_of(line) == Some("b")));
        // A letter is explained once.
        let mut seen = std::collections::HashSet::new();
        for key in lines.iter().filter_map(|line| key_of(line)) {
            if key.len() == 1 && key.chars().all(|c| c.is_ascii_alphabetic()) {
                assert!(seen.insert(key), "{key:?} is explained twice");
            }
        }
    }

    /// The lines about the panes beside the list are there only while the
    /// diff pane is shown.
    #[test]
    fn commit_list_help_lists_pane_keys_only_with_the_diff_pane() {
        let mut app = app_with(linear(3), "help-list-panes");
        let without = app.help_lines();
        assert!(!without.iter().any(|line| key_of(line) == Some("Tab")));
        app.show_commit_diff = true;
        let with = app.help_lines();
        // Five lines about the panes, nine about finding a text in the
        // diff, a file in the files and their menus, one about going
        // to a line, four about where a line comes from, six about how the
        // diff is shown.
        assert_eq!(with.len(), without.len() + 25);
        assert!(with.iter().any(|line| line.contains("find a text in the diff (Ctrl+F")));
        assert!(line_of(&with, "Tab").contains("switch focus"));
        assert!(line_of(&with, "~").contains("wrap long lines"));
        assert!(line_of(&with, "#").contains("line numbers"));
        assert!(!without.iter().any(|line| key_of(line) == Some("~")));
        // In the View section, right under `v`.
        let v = with.iter().position(|line| key_of(line) == Some("v")).unwrap();
        assert_eq!(key_of(&with[v + 1]), Some("Tab"));
    }

    #[test]
    fn debugger_help_names_the_keys_of_the_debugger() {
        let app = app_in(&Mode::Debugger, "help-debugger-keys");
        assert_eq!(app.help_title(), "Debug Log Help");
        let lines = app.help_lines();
        for (key, says) in [
            ("j/k, ↑/↓", "scroll the log"),
            ("PgUp/PgDn", "page (also P / p)"),
            ("g / G", "oldest / newest"),
            ("/", "all words typed"),
            ("c", "clear the log"),
            ("F12", "close the log (also Ctrl+J"),
            ("Esc, Bksp", "close the log"),
            ("h / ?", "open help"),
            ("q", "quit"),
        ] {
            assert!(line_of(&lines, key).contains(says), "{key:?}");
        }
    }

    #[test]
    fn squash_and_move_helps_name_their_keys() {
        let app = app_in(&Mode::Squash, "help-squash-keys");
        assert_eq!(app.help_title(), "Squash Help");
        let lines = app.help_lines();
        for (key, says) in [
            ("j/k, ↑/↓", "navigate"),
            ("PgUp/PgDn", "g / G first / last"),
            ("Space", "mark/unmark"),
            ("v", "diff pane"),
            ("Enter", "squash message"),
            ("Esc", "cancel squash mode"),
        ] {
            assert!(line_of(&lines, key).contains(says), "{key:?}");
        }
        let app = app_in(&Mode::Move, "help-move-keys");
        assert_eq!(app.help_title(), "Move Commit Help");
        let lines = app.help_lines();
        for (key, says) in [
            ("j/k, ↑/↓", "move the commit down / up"),
            ("Enter", "asks to confirm"),
            ("Esc", "cancel"),
            ("v", "diff pane"),
        ] {
            assert!(line_of(&lines, key).contains(says), "{key:?}");
        }
    }

    #[test]
    fn confirm_and_edit_helps_name_their_keys() {
        let app = app_in(&Mode::Confirm(ConfirmAction::Quit, true), "help-confirm");
        assert_eq!(app.help_title(), "Confirm Help");
        let text = app.help_lines().join("\n");
        for says in ["switch Yes / No", "Enter", "y / n", "Esc"] {
            assert!(text.contains(says), "{says:?}");
        }
        let app = app_in(&Mode::Edit, "help-edit");
        assert_eq!(app.help_title(), "Edit Help");
        let text = app.help_lines().join("\n");
        for says in ["Tab, ↑/↓   move between fields", "open message editor", "Esc        cancel edit"] {
            assert!(text.contains(says), "{says:?}");
        }
    }

    /// Help is not opened by `h` / `?` where they are letters of a text.
    #[test]
    fn help_cannot_be_opened_where_text_is_typed() {
        for mode in all_modes() {
            let app = app_in(&mode, "help-can-open");
            let typing = matches!(
                mode,
                Mode::Search
                    | Mode::Edit
                    | Mode::EditCommitMessage
                    | Mode::EditCommitField
                    | Mode::EditConflict
                    | Mode::SquashMessage
                    | Mode::RefChoice
            );
            assert_eq!(app.can_open_help(), !typing, "{mode:?}");
        }
    }

    #[test]
    fn opening_help_starts_at_its_first_line() {
        let mut app = app_with(linear(3), "help-open-top");
        app.help_scroll = 12;
        app.open_help();
        assert!(app.show_help);
        assert_eq!(app.help_scroll, 0);
    }

    /// Without a known terminal size there is nothing to scroll in.
    #[test]
    fn scrolling_needs_the_help_to_be_open() {
        let mut app = app_with(linear(3), "help-scroll-closed");
        crate::app::features::commit_list::testing::set_screen(80, 24);
        app.scroll_help(3, 0);
        app.wheel_help(false);
        assert_eq!(app.help_scroll, 0);
    }
}

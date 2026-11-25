//! Help popup content per screen.

use crate::app::App;
use crate::app::models::Mode;

impl App {
    pub fn can_open_help(&self) -> bool {
        !matches!(
            self.mode(),
            Mode::Search
                | Mode::Edit
                | Mode::EditCommitMessage
                | Mode::EditCommitField
                | Mode::SquashMessage
                | Mode::RefChoice
        ) && !self.refs_filter_input()
            && !self.options_typing()
    }

    /// Opens the help popup at its first line.
    pub(crate) fn open_help(&mut self) {
        self.show_help = true;
        self.help_scroll = 0;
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
        let Some(popup) = self.help_popup_rect() else {
            return;
        };
        let max = crate::app::layout::help_max_scroll(self.help_lines().len(), popup);
        self.help_scroll = crate::app::layout::wheel_target(
            self.help_scroll,
            self.drawn_scroll.help,
            up,
            crate::app::layout::help_text_pane(popup),
        )
        .min(max);
    }

    pub fn help_title(&self) -> &'static str {
        match self.mode() {
            Mode::Normal => "Commit List Help",
            Mode::Search => "Search Help",
            Mode::Staging => "Staging Help",
            Mode::Stash => "Stash Help",
            Mode::Refs => "Branches and Tags Help",
            Mode::UndoList => "Undo Help",
            Mode::Options => "Options Help",
            Mode::Squash => "Squash Help",
            Mode::Move => "Move Commit Help",
            Mode::Edit => "Edit Help",
            Mode::Confirm(..) => "Confirm Help",
            Mode::EditCommitMessage | Mode::EditCommitField | Mode::SquashMessage => {
                "Message Editor Help"
            }
            Mode::Debugger => "Debugger Help",
            _ => "Help",
        }
    }

    pub fn help_lines(&self) -> Vec<String> {
        match self.mode() {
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
                    "m          jump to the merge (PR) that brought commit to mainline".into(),
                    "M          back to the commit m jumped from".into(),
                    "\\, S-Enter drill into containing merge (PR), commit stays selected".into(),
                    "b / t      new branch / new tag at the selected commit (a name".into(),
                    "           is asked; U undoes). Also in the . menu".into(),
                    "Enter      drill into merge/collapsed branch commits".into(),
                    "Esc, Bksp  back to outer commit list".into(),
                    "Space      collapse/expand merge branch".into(),
                    "── Search ──".into(),
                    "/          search commits".into(),
                    "n / N      next / previous search match".into(),
                    "z          show only the search matches (again: all commits)".into(),
                    "Z          clear search (matches + filter)".into(),
                    "── View ──".into(),
                    "v          toggle diff pane".into(),
                ];
                if self.show_commit_diff {
                    lines.push("Tab        switch focus list/info/files/diff".into());
                    lines.push("           in Files: j/k p/P g/G pick a file (only its".into());
                    lines.push("           changes) or All files; a click does the same".into());
                    lines.push("PgUp/PgDn  page list or scroll diff (also P / p)".into());
                    lines.push("Esc        focus back to the list (v hides the diff)".into());
                }
                lines.extend(
                    [
                        "l / L      cycle focused (gitk) / graph / simple view (L reverse)",
                        "o          commit order: topological / strictly by date",
                        ".          open pane context menu (copy, new branch / tag here,",
                        "           branches at this commit, edit, squash)",
                        "── Commit, rewrite, stash ──",
                        "e          edit selected commit",
                        "E          move commit up/down (rewrites history)",
                        "           only commits above the newest merge; clean working tree;",
                        "           not in a drill view or filtered list",
                        "C          open squash picker (combine commits)",
                        "s          open staging (also Enter on row 0: uncommitted changes)",
                        "           on row 0: Tab to Details, then j/k p/P g/G scroll its files",
                        "S          browse stashes (view / apply / pop / drop)",
                        "B / T      branches / tags: list, switch, create, rename, delete",
                        "-          switch to the branch checked out before",
                        "U          undo the last branch change (switch, delete, ...)",
                        "u          the undo list (view 0): any change, in any order",
                        "O          options (view 7): every setting, changed there",
                        "── Views ──",
                        "1 … 7, 0   1 this list, 2 local branches, 3 remote branches,",
                        "           4 tags, 5 staging, 6 stashes, 7 options, 0 undo —",
                        "           from any of them",
                        "←→         previous / next view; a click on the first line too",
                        "> / <      more / earlier key hints on the first line (narrow",
                        "           terminal); a click on …› or ‹… does the same",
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
                        "           also: Pull; and, below the line, Reset branch to here",
                        "           (soft): commits above leave the branch, their changes",
                        "           stay staged. Asks about uncommitted changes first (stash",
                        "           offered), then a DANGER confirm. U undoes it",
                        "w          push the current branch up to the selected commit:",
                        "           newer commits stay local (asks first). Refused by git",
                        "           because the remote has other commits: a force-push is",
                        "           offered (DANGER; not for the main branch unless allowed)",
                        "mouse      a click on ghh in the first line: About (version,",
                        "           build, author); any key closes it",
                        "session    ghh starts where you left: view, selection, merge view,",
                        "           search, branches sort / filter (ghh --fresh: not once;",
                        "           setting restore_session). confirm_quit: q asks first.",
                        "           Another ghh saved a session meanwhile: q asks which to keep",
                        "r, F5      reload the list (after a commit, pull or branch",
                        "           switch outside ghh; row 0 and labels follow alone)",
                        "h / ?      open help",
                        "Ctrl+L     repaint screen (fix rendering artifacts)",
                        "mouse      drag pane borders to resize (saved on quit)",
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
                "           listed first; Space marks it resolved. No commit from".into(),
                "           here while the operation is open — F continues a pull".into(),
                "g / G      first / last file, top / end of diff".into(),
                "── Stage and commit ──".into(),
                "Space      stage / unstage selected file, move to the next".into(),
                "           list order: staged, unstaged, untracked".into(),
                "           under the panes: files (+new ~modified -deleted) and".into(),
                "           lines (+added -deleted), staged and not staged".into(),
                "a / A      stage all / unstage all".into(),
                "Enter      write the message and commit (needs staged files);".into(),
                "           with the setting `Enter in staging: fixup` it does".into(),
                "           what m does".into(),
                "c          write the message and commit, whatever the setting".into(),
                "m          put the staged changes into the last commit: no".into(),
                "           message, the commit keeps its own and gets a new hash".into(),
                "           (git commit --amend --no-edit). Asks first and names".into(),
                "           the commit; DANGER, No preselected, when it is already".into(),
                "           on the remote. Not into a merge commit. U undoes it:".into(),
                "           the commit as it was, the changes staged again".into(),
                "           in the editor: Enter adds a line, Ctrl+Shift+Enter or".into(),
                "           Ctrl+S executes the selected button, Tab switches".into(),
                "           Save / Cancel, Esc view mode, Ctrl+V pastes".into(),
                "           view mode: cc (or dd) cuts the line, yy copies it,".into(),
                "           p / P paste below / above, Alt+↑↓ (Alt+j/k) move it".into(),
                "── Views ──".into(),
                "1…7 0 ←→   views: 1 commit list, 2-4 branches and tags, 6 stashes,".into(),
                "           7 options, 0 undo".into(),
                "B T S u O  branches / tags / stashes / undo list / options; U undoes".into(),
                "-          switch to the branch checked out before".into(),
                "── Other ──".into(),
                "r          reload status now (changes made outside show".into(),
                "           by themselves within a few seconds)".into(),
                "           The files are read in the background: the screen".into(),
                "           opens with the last known list, the status line".into(),
                "           says Refreshing… until the reading is in".into(),
                "Esc        diff: back to file list; file list: back to commits".into(),
                "Backspace  same as Esc".into(),
                "h / ?      open help".into(),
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
                    "Dates      To pre-fills from From on focus".into(),
                    "File opts  action filter + full-history checkbox when a file is set".into(),
                    "Scope      in a merge view (Enter on a merge) the search looks at".into(),
                    "           the commits of that view only; the title says so.".into(),
                    "           Leaving the view clears those results, not the input".into(),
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
                    F::Branch,
                    F::Tag,
                ] {
                    let rules = crate::ui::popups::search::hint_for(field)
                        .trim_start_matches("Ctrl+U: clear field. ");
                    let label = match field {
                        F::Quick => "Quick",
                        F::DateFrom => "Date",
                        F::File => "File",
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
                "h / ?      open help".into(),
                "q          quit".into(),
            ],
            Mode::Stash => vec![
                "── Move around ──".into(),
                "j/k, ↑/↓   select stash, or scroll changes when focused".into(),
                "g / G      first / last (stash or line)".into(),
                "Tab        switch focus: stash list / changes".into(),
                "PgUp/PgDn  page the pane that has the focus".into(),
                "mouse      drag a border between panes to resize; saved on quit".into(),
                "── Stash ──".into(),
                "a          apply to working tree (stash is kept)".into(),
                "p          pop: apply, then remove from stash list".into(),
                "d          drop: delete without applying".into(),
                "── Views ──".into(),
                "1…7 0 ←→   views: 1 commit list, 2-4 branches and tags, 5 staging,".into(),
                "           7 options, 0 undo".into(),
                "B T s u    branches / tags / staging / undo list; U undoes".into(),
                "-          switch to the branch checked out before".into(),
                "── Other ──".into(),
                "r          reload stash list".into(),
                "Esc, Bksp  back to commit list".into(),
                "h / ?      open help".into(),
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
                "mouse      click selects, wheel moves; values change by key only".into(),
                "── Change a setting ──".into(),
                "Space      yes / no: the other; one of several: the next;".into(),
                "           a number: one up".into(),
                "Enter      the same; a number or a text: type it (Enter sets,".into(),
                "           Esc leaves it), a number is kept in its range".into(),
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
                "           entry of this repository in the settings file".into(),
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
                "1…6 0 ←→   views; this one is 7 and O".into(),
                "B T s S u  branches / tags / staging / stashes / undo list".into(),
                "           The settings `menu.options` and `menu.undo` (group".into(),
                "           Looks) take Options and Undo out of the first line;".into(),
                "           their keys still open them".into(),
                "── Other ──".into(),
                "Esc, Bksp  clear the filter; then back to the commit list".into(),
                "h / ?      open help".into(),
                "q          quit".into(),
            ],
            Mode::UndoList => vec![
                "── Move around ──".into(),
                "j/k, ↑/↓   select a recorded change (newest on top)".into(),
                "mouse      click selects, double click = Enter, wheel moves".into(),
                "── Undo ──".into(),
                "Enter      undo the selected change (asks first); any line,".into(),
                "           in any order — each is checked on its own".into(),
                "U          undo the newest change".into(),
                "d          forget the line without undoing (asks)".into(),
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
                "Tab        focus: list / changes; j/k, PgUp/PgDn, p/P, g/G".into(),
                "           drive the pane that has the focus".into(),
                "mouse      wheel over the changes scrolls them; drag a border".into(),
                "           between panes to resize, saved on quit".into(),
                "── Views ──".into(),
                "1…7 0 ←→   views".into(),
                "B T s S O  branches / tags / staging / stashes / options".into(),
                "-          switch to the branch checked out before".into(),
                "── Other ──".into(),
                "Esc, Bksp  changes: back to the list; list: the commit list".into(),
                "h / ?      open help".into(),
                "q          quit".into(),
            ],
            Mode::Refs => vec![
                "── Move around ──".into(),
                "j/k, ↑/↓   select a ref; with the focus on the commits: select".into(),
                "           a commit; on the changes: scroll them".into(),
                "PgUp/PgDn  page the pane that has the focus (also P / p);".into(),
                "           g / G first / last".into(),
                "Tab        focus: list / commits of the ref / changes of the".into(),
                "           selected commit (Shift+Tab the other way)".into(),
                "v          hide / show commits and changes (hidden below 100".into(),
                "           columns); local, remote and tags each remember".into(),
                "           their own, also after a restart".into(),
                "mouse      click selects a ref or a commit; wheel moves or scrolls;".into(),
                "           drag a border between panes to resize, saved on quit".into(),
                "── Switch ──".into(),
                "Enter      switch to the branch; a remote branch proposes a".into(),
                "           local one; a tag is checked out detached".into(),
                "           uncommitted changes: asks (stash / take / discard)".into(),
                "-          switch to the branch checked out before".into(),
                "── Create, rename, delete ──".into(),
                "n          new branch at the selected ref".into(),
                "t          new tag at the selected ref (lightweight or annotated)".into(),
                "           in the name popups: ↑ / ↓ walk the names you typed".into(),
                "           before (typing first: only those that match), Tab".into(),
                "           completes, Ctrl+X forgets the one shown, Esc gives your".into(),
                "           text back. The options: Tab, or Ctrl+↑ / Ctrl+↓".into(),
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
                "           the settings allow it (Options, group Force-push)".into(),
                "X          delete the branch or tag on the remote (DANGER, asks)".into(),
                "           network commands run in the background; the status".into(),
                "           line names the one running".into(),
                "── Undo ──".into(),
                "U          undo the last change of a branch (asks first)".into(),
                "u          the undo list (view 0): any change, in any order".into(),
                "── Filter and sort ──".into(),
                "/          filter: every word in name, author or subject".into(),
                "           Enter keeps it, Esc clears it".into(),
                "           in the filter and in the name of a popup: ←/→,".into(),
                "           Home/End, Ctrl+←/→ by word, Backspace/Delete at the".into(),
                "           cursor, Ctrl+U clears, Ctrl+V pastes".into(),
                "o          sort: updated / name / recently checked out".into(),
                "Merged     column: is all of it in the main branch? yes; no +27 =".into(),
                "           27 of its commits are not there (marked + in the".into(),
                "           commits pane); main = the main branch itself. The".into(),
                "           Details pane says it in a sentence".into(),
                "y          copy the name".into(),
                "── Views ──".into(),
                "2 3 4      local branches / remote branches / tags".into(),
                "1 5 6 7 0  commit list / staging / stashes / options / undo list".into(),
                "B T s S u  branches / tags / staging / stashes / undo list, as in".into(),
                "           every view; O options".into(),
                "←→         previous / next view; a click on the first line too".into(),
                "> / <      more / earlier key hints on the first line".into(),
                "── Other ──".into(),
                "r          reload the lists".into(),
                "           * checked out, - the branch before it, w checked out".into(),
                "           in another worktree".into(),
                "           + in the commits: not in the main branch".into(),
                "Esc, Bksp  back (clears a filter first)".into(),
                "h / ?      open help".into(),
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
                "h / ?      open help".into(),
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
            Mode::EditCommitMessage | Mode::EditCommitField | Mode::SquashMessage => [
                "── Edit mode [INSERT] ──",
                "typing     text; Enter adds a line",
                "Ctrl+Shift+Enter, Ctrl+S   execute the selected button",
                "Tab        switch Save / Cancel",
                "Ctrl+V     paste from the clipboard, line breaks kept",
                "←→↑↓       move; Home / End: line start / end;",
                "           Ctrl+Home / Ctrl+End: first / last line",
                "Esc        to view mode",
                "F1         this help",
                "── View mode [VIEW ONLY] ──",
                "Enter      execute the selected button (Ctrl+S too)",
                "Tab        switch Save / Cancel",
                "i          edit at the cursor",
                "a / A      edit after the cursor / at the end of the line",
                "o / O      new line below / above, and edit",
                "h j k l    move (arrows too); 0 / $: line start / end",
                "x, Delete  delete the character",
                "cc, dd     cut the line: removed, kept for paste",
                "yy         copy the line",
                "p / P      paste the kept line below / above this line",
                "Alt+↓ / Alt+↑   move the line down / up (also Alt+j / Alt+k)",
                "── Earlier messages ──",
                "Alt+p / Alt+n   the older / newer message you committed with",
                "           (the whole message; the title says which of how many).",
                "           With text typed: only messages that have the words of",
                "           the cursor's line. Alt+n past the newest: your text back",
                "↑ / ↓      the same, in an empty message, for as long as you",
                "           only press them. Any other key (a letter, →, End)",
                "           keeps the message shown; then they move the cursor",
                "Tab        edit mode, cursor at the end of the first line:",
                "           complete to an earlier message whose subject starts",
                "           with what is typed — subject and body (a body you",
                "           wrote yourself stays, then only the subject comes);",
                "           Tab again: the next one. Nothing to complete: Tab",
                "           switches Save / Cancel, as always",
                "Esc        cancel; asks first when the text changed",
                "? , F1     this help",
                "── Notes ──",
                "           The kept line lives while the editor is open; it is",
                "           not the system clipboard (Ctrl+V pastes that).",
                "           Save changes nothing yet: the commit, edit or squash",
                "           asks in its own confirm popup afterwards.",
                "           A click on a button executes it; a click outside the",
                "           popup is Esc.",
            ]
            .map(String::from)
            .to_vec(),
            Mode::Confirm(..) => vec![
                "←→, Tab     switch Yes / No".into(),
                "Enter      confirm selected choice".into(),
                "y / n      quick confirm / cancel".into(),
                "Esc        cancel".into(),
                "h / ?      open help".into(),
            ],
            Mode::Debugger => vec![
                "j/k, ↑/↓   scroll log".into(),
                "PgUp/PgDn  page (also P / p)".into(),
                "g / G      oldest / latest".into(),
                "c          clear log".into(),
                "D, Esc, Backspace  close debugger".into(),
                "h / ?      open help".into(),
                "q          quit".into(),
            ],
            _ => vec!["Enter, Esc  close help".into()],
        }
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
        let divider = |line: &String| line.starts_with('─');
        for mode in [
            Mode::Normal,
            Mode::Staging,
            Mode::Search,
            Mode::Squash,
            Mode::Stash,
            Mode::UndoList,
            Mode::Options,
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

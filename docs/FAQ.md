# ghh FAQ

Questions and the key or option that answers each. Keys are typed in
the commit list unless a row says otherwise. The same keys are listed
inside the tool: `h` or `?` opens help for the screen you are on. The
"More" column links to the longer explanation where there is one.

The same list at the command line, without opening a repository:
`ghh faq`. Words narrow it: `ghh faq stash`, `ghh faq move conflict`
(every word must appear in the section title, question or answer),
`ghh faq 3` (a section), `ghh faq 3.7` (one row), `ghh faq -k E` (rows
whose answer names the key `E`, case kept). `--json` prints the rows as
JSON. A new row goes at the end of its section: the command reads this
file, and `just check` fails on a number out of order.

## 1. Looking around

| # | Question | Answer | More |
|---|---|---|---|
| 1.1 | How do I open a repository? | `ghh` in it, or `ghh ~/some/repo` | [README](../README.md#repository-path) |
| 1.2 | How do I move through the list? | `j`/`k` or arrows, `PgUp`/`PgDn` (or `P`/`p` on a keyboard without them), `g`/`G` for top and bottom | |
| 1.3 | How do I see what a commit changed? | in the diff pane beside the list: it is open unless you closed it (setting `show_details`). `v` shows and hides it; `Tab` moves focus to it, `Esc` gives the focus back to the list | |
| 1.4 | How do I change how the graph is drawn? | `l` cycles focused (gitk-style), graph and simple; `L` goes the other way | [architecture](ARCHITECTURE.md#the-commit-graph) |
| 1.5 | How do I hide the commits of a merged branch? | `Space` on the merge collapses and expands it | |
| 1.6 | How do I see only what one merge brought in? | `Enter` on the merge drills in; `Esc` or `Backspace` goes back (the first line of the screen says so while you are inside) | |
| 1.7 | Which pull request did this commit come in with? | `m` jumps to the merge that brought it to the main line; `M` goes back to the commit you came from | [README](../README.md#find-the-pr-merge-of-any-commit-m) |
| 1.8 | How do I jump between branch tips and tags? | `{` and `}`: previous and next labelled commit | |
| 1.9 | How do I go to a commit's parent or child? | `[` first parent, `]` nearest child | |
| 1.10 | How do I list commits strictly by date? | `o` switches between topological order and date order | |
| 1.11 | How do I resize the panes? | drag a border with the mouse; the layout is saved on quit | [settings](SETTINGS.md) |
| 1.12 | How do I copy a hash or a message? | `.` or right-click opens the pane's menu | |
| 1.13 | How do I see the changes of one file of a commit only? | `v`, then click the file in the Files column left of the diff (or `Tab` to the column, `j`/`k`). `All files` on top shows everything again. The same column is beside the changes of a stash, of a line of the undo list and of a commit in branches / tags | [README](../README.md#changed-files-beside-the-diff) |
| 1.14 | I committed, pulled or switched branch in another terminal. How do I see it? | `r` (or `F5`) reloads the list; the status line asks for it when HEAD moved. Edited files (row 0) and moved branch or tag labels show by themselves within a few seconds | [README](../README.md#changes-made-outside-ghh-r) |
| 1.15 | How do I see my branches and tags, and which are merged? | `B` (branches) or `T` (tags): update, author, upstream, merged into the main branch; `/` filters, `o` sorts, `2` `3` `4` switch local / remote / tags | [branches and tags](BRANCHES-AND-TAGS.md) |
| 1.16 | How do I see the commits of a branch that is not merged? | `B`, select it: the right pane shows its last commits, `+` marks the ones not in the main branch | [branches and tags](BRANCHES-AND-TAGS.md#preview-and-details) |
| 1.17 | How do I switch to another branch? | `B`, select it (`/` finds it), `Enter`. `-` goes back to the branch before. With uncommitted changes ghh asks: stash, take along, discard or cancel | [branches and tags](BRANCHES-AND-TAGS.md#switch) |
| 1.18 | How do I check out `origin/some-branch`? | `3` (remote branches), select it, `Enter`: ghh proposes a local branch tracking it, name filled in | [branches and tags](BRANCHES-AND-TAGS.md#check-out-a-remote-branch) |
| 1.19 | How do I create, rename or delete a branch? | in `B`: `n` new at the selected ref, `R` rename, `d` delete (asks; DANGER when commits exist only on it) | [branches and tags](BRANCHES-AND-TAGS.md#create-rename-delete) |
| 1.20 | I deleted the wrong branch. | `U` brings it back at the same commit (asks first); works for switch, rename, create, upstream and tags too, also after a restart | [branches and tags](BRANCHES-AND-TAGS.md#undo) |
| 1.21 | How do I create or delete a tag? | `B` or `T`, select the ref, `t`: name, then lightweight or annotated (asks for a message). `d` on a tag deletes it, `R` renames it; local only | [branches and tags](BRANCHES-AND-TAGS.md#tags) |
| 1.22 | How do I get from one screen to another quickly? | the numbers in the first line: `1` commit list, `2` local branches, `3` remote branches, `4` tags, `5` staging, `6` stashes, `7` options, `0` undo list, from any of them; `←` / `→` step through them, a click on a name goes there | [README](../README.md#views-1--7-0) |
| 1.23 | The keys on the first line end in `…›`. | the terminal is too narrow for all of them: `>` (or a click on `…›`) shows the next ones, `<` goes back; `h` lists every key | [README](../README.md#views-1--7-0) |
| 1.24 | How do I make a branch or a tag at an older commit? | in the commit list select the commit, `.` (or right click), "New branch here…" or "New tag here…" | [branches and tags](BRANCHES-AND-TAGS.md#create-rename-delete) |
| 1.25 | Can I undo something that is not the last thing I did? | `u` or `0` lists the recorded branch and tag changes (20 kept, setting `undo_keep`); `Enter` on any line undoes that one, the others stay. A line that cannot be undone now says why | [branches and tags](BRANCHES-AND-TAGS.md#undo) |
| 1.26 | How do I fetch, push, or delete a branch on the remote? | `f` in any view fetches all remotes (with prune); in the branches views, `w` pushes the selected branch or tag (asks), `X` deletes it on the remote (DANGER, default No). They run in the background | [branches and tags](BRANCHES-AND-TAGS.md#remote) |
| 1.27 | In the undo list, how do I see the files a line is about? | the Changes pane beside the list (terminal of 100 columns or more): the changes a switch set aside, what differs between the two branches, or the commit of a deleted or created branch or tag. Its Files column lists them: click one (or `Tab` to the column, `j`/`k`) to see only its changes. `v` hides / shows the pane, `Tab` twice focuses the changes, then `PgUp` / `PgDn` scroll them | [branches and tags](BRANCHES-AND-TAGS.md#undo) |
| 1.28 | How do I see what a commit of another branch changed, without switching to it? | in the branches or tags view (`B`, `T`, `2`–`4`) select the ref, `Tab` to its commits, `j`/`k` to the commit: the Changes pane under them shows its files and its diff (pick a file to see only its changes). `v` hides / shows both panes (they need a terminal of 100 columns) | [branches and tags](BRANCHES-AND-TAGS.md#preview-and-details) |
| 1.29 | Can I fix a typo in the middle of the branches filter or of a new branch name? | yes: `←`/`→`, `Home`/`End`, `Ctrl+←`/`Ctrl+→` (by word) move the cursor, `Backspace`/`Delete` remove at it, `Ctrl+U` clears, `Ctrl+V` pastes | [branches and tags](BRANCHES-AND-TAGS.md#filter) |
| 1.30 | Can I make a pane wider or taller? | drag the border between two panes with the mouse, in every view. Each view (commit list, staging, stashes, branches and tags, undo) keeps its own sizes; they are saved on quit and restored | [settings](SETTINGS.md) |
| 1.31 | `PgUp` / `PgDn` scroll the wrong pane. | they act on the pane that has the focus (yellow border), like `j`/`k`, `p`/`P` and `g`/`G`; `Tab` moves the focus | |
| 1.32 | I hid the commits pane with `v` in local branches. Why is it still there in remote branches? | every view has its own `v`: commit list, local branches, remote branches, tags, undo. Each is kept while you move between views and after a restart | [settings](SETTINGS.md) |
| 1.33 | I have ten local commits and want to push only the first four. | in the commit list put the cursor on the fourth and press `w` (or `.` → "Push the branch up to here…"): the branch is pushed up to that commit, the rest stays local. From a shell: `git push origin <commit>:refs/heads/<branch>` | [branches and tags](BRANCHES-AND-TAGS.md#push-only-up-to-a-commit) |
| 1.34 | How do I pull? | `F` in any view: it fetches the remote of the current branch and fast-forwards. Uncommitted changes are kept; when the pull rewrites a file you changed it asks first (stash, pull, put back). When both sides have new commits it asks once: rebase or merge. `U` undoes a pull | [branches and tags](BRANCHES-AND-TAGS.md#pull) |
| 1.35 | A pull stopped on a conflict. What now? | resolve the files in your editor; in staging (`5`) they are on top, marked `[U]` — `Space` marks one resolved; then `F` and Continue. Or `F` and Abort: everything is as before the pull, uncommitted changes included. The status line of every view reminds you until then | [branches and tags](BRANCHES-AND-TAGS.md#a-conflict) |
| 1.36 | Can pull always rebase (or always merge) without asking? | `pull_mode: "rebase"` or `"merge"` in the settings, or git's own `pull.rebase`. A rebase still asks when it would rewrite a commit that is already on another remote branch | [settings](SETTINGS.md) |
| 1.37 | ghh opened in another view than the commit list, with my last search typed in. Why? | it starts where you left: view, selected commit, merge view, what was typed in the search (`/` then `Enter` runs it; `restore_search: true` runs it on start), sort and filter of the branches lists, the file picked in a Files column, a commit message not committed. `ghh --fresh` starts plain once; `restore_session: false` in the settings turns it off | [README](../README.md#start-where-you-left) |
| 1.38 | I run two ghh on the same repository. Do they disturb each other's session? | no. The first to quit saves its session; one that quits later, and would replace a session it did not start from, asks: keep the other (preselected), save this one, or cancel. `Ctrl+C` never replaces another's. A replaced session is kept: `ghh --previous-session`. Setting `session_conflict` answers for you. The undo list is shared: a change made in one can be undone from the other | [README](../README.md#start-where-you-left) |
| 1.39 | Can ghh ask before it quits? | `confirm_quit: true` in the settings: `q` asks `Quit ghh?` (Yes preselected); `Ctrl+C` quits at once | [settings](SETTINGS.md) |
| 1.40 | What does `no +27` in the Merged column of a branch (In main, for a tag) mean? | it is not merged into the main branch: 27 of its commits are not there. `yes` = all of it is in the main branch (deleting the branch loses no commit), `main` = the main branch itself. For a tag the question is whether the tagged commit is in the main branch. The Details pane under the list says it in a sentence, and the commits pane marks those commits with `+` | [branches and tags](BRANCHES-AND-TAGS.md#columns) |
| 1.41 | My push was refused after I rewrote a commit that was already pushed. | ghh asks whether to force-push: a DANGER question that lists the commits the remote would lose, No preselected; Yes pushes only while the remote is still at the commit shown, and `U` puts the old one back. Not offered for the main branch and for tags unless the settings allow it (`O`, group Force-push) | [README](../README.md#force-push-after-a-refused-push) |
| 1.42 | A diff only says a file is binary. How big is it, and from when? | the diff names it with size and date before and after: `before  48.2 KB  2026-03-01 14:20  (commit a1b2c3d)` / `after …`. The date of a committed version is its commit's; of a staged or changed file, the file's time on disk | [README](../README.md#changed-files-beside-the-diff) |
| 1.43 | Can I see an image that changed, not only its size? | yes: under the size and date lines of a png, jpg, gif, webp or bmp the diff shows the picture, before and after side by side, drawn with coloured half blocks (coarse: two pixels per character). Switch it off with `image_preview: "off"` (`O`: Pictures of image files in a diff) | [README](../README.md#changed-files-beside-the-diff) |
| 1.44 | How do I make a branch or a tag at a commit I see in the list? | put the cursor on it and press `b` (branch) or `t` (tag); a name is asked. Also in the `.` menu. `U` undoes it | [README](../README.md#branches-and-tags-b-t) |
| 1.45 | What does a double click do? | on a row of a list, what its main key does: `Enter` in the commit list on row 0 (opens staging), on a merge or a hidden row (its merge view), on a branch or tag (switch) and on a setting (change it), and in the undo list; `Space` on a file in staging (stage / unstage); `p` on a stash (pop, asks first). On a plain commit and in the text panes it selects the word under the pointer, more with each further click | [README](../README.md#uncommitted-changes-row-0) |
| 1.46 | A line of a diff is longer than the pane. How do I read its end? | `Shift+→` / `Shift+←` (or `)` / `(`) move the diff sideways, `Shift+End` / `Shift+Home` (or `$` / `^`) go to the end / the start, the sideways wheel works too. Or press `~`: long lines are wrapped onto the next rows (setting `diff_wrap`) | [README](../README.md#changed-files-beside-the-diff) |
| 1.47 | What are the two numbers before each line of a diff, and can I hide them? | the number of the line in the file before the change and after it (a removed line has only the first, an added line only the second). `#` in any view with a diff hides and shows them. Setting `diff_line_numbers`, on by default; a selection by the mouse leaves the numbers out | [README](../README.md#changed-files-beside-the-diff) |
| 1.48 | The status line of the commit list was gone after I looked at the stashes. | not any more: every view keeps its own status line. What the list said (`Full history loaded…`) is back when you return, and what it has to say while another view is open waits for it | [README](../README.md#views-1--7-0) |
| 1.49 | Was my tag pushed? | the Remote column of the tags (`T`, `4`) says: `yes`, `no` (`w` pushes it), `differs` (the remote has that name on another commit), `?` (the remote did not answer; `r` asks again). ghh asks the remote once, in the background, when the tags are shown; `r`, a fetch and a push ask again. `tags_remote_check: false` in the settings: only `r` asks | [branches and tags](BRANCHES-AND-TAGS.md#columns) |
| 1.50 | How do I find a word inside a diff? | `/` with the focus in the diff pane (`Tab` goes there), or `Ctrl+F` from any pane: a find bar opens on the lower border of the pane, every occurrence is marked while you type. `Enter` keeps the search, then `n` / `N` (or `]` / `[` from any pane) go to the next / previous match; `z` shows only the lines with a match and `z` again all of them; `Z` or `Esc` drops the search. Small letters find either case, a capital makes case count. In the commit list `/` outside the diff pane is still the search of the commits | [README](../README.md#changed-files-beside-the-diff) |
| 1.51 | How do I find a file in a long list of changed files? | `/` with the focus in the files pane (the Files column beside a diff, the file list of staging): type a part of the path, the first file that has it is picked. `Enter` keeps the search, `n` / `N` go to the next / previous file found, `z` lists only the files found, `Z` or `Esc` drops the search and its bar | [README](../README.md#changed-files-beside-the-diff) |
| 1.52 | How do I copy the path of a file, or open it in my editor? | `.` on the file in a files pane, or a right click on it: Copy relative path, Copy full path, Copy file name, Find this file in history, Open in editor (`$VISUAL` or `$EDITOR`). In a diff the menu has Copy path:line for the line under the mouse | [README](../README.md#changed-files-beside-the-diff) |
| 1.53 | How big is a file that a diff changes? | the line under its header says: `size 12.4 KB → 12.9 KB (+512 B)`, `(new)`, `(deleted)` or `(same)`. A file that is not staged or untracked also shows when it was written on disk (`on disk 2026-12-04 08:10`); a committed version has no time of its own, the commit's date is in Details. A binary file has its own lines (1.42) | [README](../README.md) |

## 2. Finding commits

| # | Question | Answer | More |
|---|---|---|---|
| 2.1 | How do I search? | `/`, fill one or more fields, `Enter` | |
| 2.2 | What can I search by? | quick text, hash, message, author, date range, file, branch, tag | the search popup's hint line |
| 2.3 | How do I go to the next match? | `n` next, `N` previous | |
| 2.4 | How do I show only the matches? | `z` filters the list; `z` again removes the filter | |
| 2.5 | How do I drop the search completely? | `Z` | |
| 2.6 | How do I clear one search field? | `Alt+Backspace` (mac: `Option+Delete`) or `Ctrl+U` | [README](../README.md#search-clearing-an-input-field) |
| 2.7 | Which commits touched this file? | `/`, then the File field; it completes paths with `Tab`. `/docs/x.md` is that path from the top (fast; `Tab` writes it so); without the `/` (`x.md`, `docs/x.md`) it is found in any folder, which is slow on a large repository; case does not count. With the diff pane open (`v`) the file is picked in the Files column of each commit you come to (`n` / `N`), so the diff shows that file; `All files` shows the rest | [README](../README.md#changed-files-beside-the-diff) |
| 2.8 | I am inside a merge (after `Enter` on it). What does `/` search? | the commits of that view only — the popup title says "Search this merge view". To search everything: `Backspace` out of the view (the search of the list outside is back as it was, inputs and results), then `/` `Enter` | [README](../README.md#search-inside-a-merge-view) |
| 2.9 | Inside a merge view, `\\` on a commit said "Already showing the merge of this commit". How do I open the merge inside it? | it does that now: inside a view `\\` opens the merge *inside the view* that brought the commit in, one level down with each press (`Backspace` comes back up); `m` jumps to that merge row. Only a commit on the view's own line has nothing below it | [README](../README.md#find-the-pr-merge-of-any-commit-m) |
| 2.10 | A File search takes long on a large repository. Is ghh stuck? | no: git reads every branch for it (seconds; minutes for a glob on the Linux kernel) while ghh stays usable, and the matches are shown as git finds them: the first one within a second, the count grows (`Search 1/284…`). `n` / `N` walk what is known so far; `z` waits for the end. The status line says `Searching files…`; `Esc` in the commit list stops it and keeps what was found. Faster: "Full history" off, a file instead of a glob, or a search inside a merge view | [README](../README.md#file-search-on-a-large-repository) |
| 2.11 | How do I add an OR to a search field from the keyboard? | `→` at the end of the field's text goes to `[ OR ]` (once more: `[ clear ]`), `Enter` or `Space` presses it, `←` comes back. Or type ` OR ` (upper case, a space each side) | [README](../README.md#search-clearing-an-input-field) |

## 3. Changing history

Every row here rewrites commits: the changed commit and everything
above it get new hashes, and a branch that was already pushed needs a
force-push afterwards. Each asks before doing anything.

| # | Question | Answer | More |
|---|---|---|---|
| 3.1 | How do I fix a commit message? | `e`, `Enter` on the message, edit, save | |
| 3.2 | How do I change the author or the date of a commit? | `e`, move to the field with `Tab`, type, `Enter` | |
| 3.3 | How do I do that from a script? | `ghh --hash <hash> --mod-commit "text"` (also `--mod-author`, `--mod-email`, `--mod-date`); `-y` skips the question | |
| 3.4 | How do I squash commits into one? | `C` on the commit to keep (marked `B` at the start of its row), `Space` on the ones to fold in (marked `S`), `Enter`; the combined message opens in view mode: `Enter` saves it, `i` edits it first (then `Ctrl+Shift+Enter` or `Ctrl+S` saves) | |
| 3.5 | Why does squash refuse my selection? | the commits must be a contiguous range on the current branch and none may be a merge | [architecture](ARCHITECTURE.md#rewriting-history) |
| 3.6 | How do I reorder commits? | `E`, slide the commit with `↑`/`↓`, `Enter` | [README](../README.md#move-a-commit-up-or-down-e) |
| 3.7 | A move stopped on a conflict. Now what? | fix the files, stage them, press `E`: continue or abort. Plain `git rebase --continue` / `--abort` works too | [README](../README.md#move-a-commit-up-or-down-e) |
| 3.8 | Why can't I move this commit? | only commits above the newest merge can move, and the working tree must be clean | |
| 3.9 | I rewrote something by mistake. How do I get it back? | `git reflog` in a shell shows the branch before the change; `git reset --hard <that hash>` returns to it | |
| 3.10 | How do I take my last commits apart again but keep their changes? | in the commit list, `.` on the commit to go back to, "Reset branch to here, keep changes staged…" (a soft reset: `git reset --soft <commit>`). The commits above leave the branch, their changes are staged. Uncommitted changes of your own can be stashed first; it asks as DANGER and `U` undoes it | [README](../README.md) |
| 3.11 | I squashed, edited or moved a commit and want the old history back. | `U` right after it (it asks first), or `u` / `0` and `Enter` on its line later: the branch goes back to the commit it was at. Works while the branch is still where the rewrite left it; uncommitted changes are kept. A dropped stash comes back the same way | [undo](BRANCHES-AND-TAGS.md#undo) |

## 4. Staging and stashes

| # | Question | Answer | More |
|---|---|---|---|
| 4.1 | How do I commit my changes? | `s`, `Space` on each file (it moves on to the next one; `a` stages all), `Enter`, type the message in the editor, `Ctrl+Shift+Enter` (or `Ctrl+S`) saves. The line under the panes counts what is staged; `Enter: commit` joins it when something is | |
| 4.2 | How do I unstage a file? | select it in the staged group on top and press `Space`; `A` unstages everything (`a` stages everything) | |
| 4.3 | How do I write a longer commit message? | the editor `Enter` opens in staging takes as many lines as you like: `Enter` adds a line, `Ctrl+Shift+Enter` or `Ctrl+S` saves; first line is the subject | [README](../README.md#message-editor) |
| 4.4 | Can I stage part of a file? | no, whole files only | [not built](ARCHITECTURE.md#not-built) |
| 4.5 | How do I look at my stashes? | `S` | [README](../README.md#browse-stashes-s) |
| 4.6 | How do I bring a stash back? | in the stash screen: `a` applies and keeps it, `p` applies and removes it | [README](../README.md#browse-stashes-s) |
| 4.7 | How do I delete a stash? | `d` in the stash screen; it asks, and the default is No | |
| 4.8 | What is row 0, "Uncommitted changes", on top of the list? | everything not committed yet: staged, unstaged and untracked files. Select it to see the files in Details, `Tab` to Details scrolls a long file list, `v` shows their changes, `Enter` opens staging. No such row when the working tree is clean | [README](../README.md#uncommitted-changes-row-0) |
| 4.9 | In what order are uncommitted files listed? | staged first, then unstaged, then untracked (`?`), by path inside each group; the same in staging, in row 0's Files column and Details, and in its diff. A file you stage moves up into the staged group; the cursor goes to the file that was under it | |
| 4.10 | How do I move fast through a long file list or diff in staging? | `PgDn`/`PgUp` (or `p`/`P`) page the pane that has focus, `g`/`G` jump to its start and end; `Tab` switches between file list and diff | |
| 4.11 | How do I leave the staging screen? | `Esc` or `Backspace` from the file list; from the diff either one goes to the file list first | |
| 4.12 | I changed a file in my editor while staging was open. Do I have to reload? | no, the file list and the diff follow within a few seconds; the cursor stays on its file. `r` reads the status at once | [README](../README.md#changes-made-outside-ghh-r) |
| 4.13 | What do the numbers under the staging panes mean? | `Staged: +1 ~2 -0 (3 files)   +120 -14 lines`: new, modified and deleted files, then lines added and deleted — what the commit would hold. `Not staged:` the same for the rest, untracked files counted as new. A changed line counts as one deleted and one added, as in git. On a narrow screen the gaps and the word `lines` go, so the keys at the end of the row (`Enter: commit`, `m`, `W: stash`) stay whole: `(3 files) +120 -14` | |
| 4.14 | The staging status line says `Refreshing…`. | the files are being read again in the background; the list on screen is the last known one and is corrected when the reading is in (at once on most repositories, a fraction of a second on a very large one). Keys work meanwhile; `…` instead of numbers means the counters were not read yet | [README](../README.md#changes-made-outside-ghh-r) |
| 4.15 | How do I reorder the lines of a commit message? | in the editor press `Esc` for view mode: `Alt+↑` / `Alt+↓` (or `Alt+k` / `Alt+j`) move the line; `cc` cuts it, `p` / `P` paste it below / above another; `yy` copies. `i` goes back to typing | [README](../README.md#message-editor) |
| 4.16 | Where are the keys of the message editor listed? | in the editor: `?` in view mode (`Esc` first when you are typing), or `F1` in either mode. The line above the buttons shows the most used ones | [README](../README.md#message-editor) |
| 4.17 | I forgot a change in my last commit. Do I need a second commit and a rebase? | no: stage it and press `m` in staging. It goes into the last commit, which keeps its message (`git commit --amend --no-edit`). Asks first; DANGER when the commit is already pushed. `U` undoes it | [README](../README.md#uncommitted-changes-row-0) |
| 4.18 | Can `Enter` in staging always do that? | `commit_mode: "fixup"` in the settings (`O`: Enter in staging). `c` then makes a normal commit with a message | [settings](SETTINGS.md) |
| 4.19 | Can I reuse a commit message or a branch name I typed before? | yes: in a name popup `↑` / `↓` walk the earlier names (type first to narrow them, `Tab` completes); in a message editor `Alt+p` / `Alt+n` walk the earlier messages (`↑` / `↓` too while the message is empty). Kept per repository; `complete_from_repo: true` also offers existing commit subjects, branches and tags | [README](../README.md#earlier-messages-and-names----altp--altn) |
| 4.20 | Staging says `History still loading. Wait before committing.` | in a very large repository the commits are still being read. Staging itself works meanwhile — files, diffs, `Space`, writing the message — only the commit waits, because it changes the list that is still being filled. Press the key again when the status line of the commit list says the history is loaded; the message is kept | [README](../README.md#uncommitted-changes-row-0) |
| 4.21 | How do I stash my changes? | `W` in staging (`s`): the staged and not staged changes go into one stash, as `git stash` does it: a new file only when it is staged, the others stay. A popup asks for a name; empty names it `ghh: stash of <branch>`. With something staged the popup also offers "Stash staged changes only" (git 2.35 or later): the rest stays where it is; when git refuses, a popup shows what it said and nothing is changed. `S` shows it, `p` there puts it back. Not while a merge or rebase is in progress | [README](../README.md#uncommitted-changes-row-0) |
| 4.22 | A folder inside my repository has a `.git` of its own. What is the `[R]` row in staging, and what does `a` do with it? | a repository inside the working tree that is not a submodule is the last row of staging, marked `[R]` and `git repository`. It is not a change: no row 0 for it, not counted, and `a` (stage all) leaves it out and says so; staged as files it would be a pointer nobody who clones could follow. `Space` on it makes it a submodule (4.23). To leave it out for good: a line in `.gitignore` | [README](../README.md#uncommitted-changes-row-0) |
| 4.23 | How do I make that folder a submodule? | `Space` on its `[R]` row in staging. The URL is taken from its remote (a choice when it has several, typed or pasted when it has none); one question shows URL, commit and what is written, then the submodule and `.gitmodules` are staged. Nothing is cloned and the folder is not touched. Refused with the reason when the folder has no commit yet or something of an older submodule is in the way | [README](../README.md#uncommitted-changes-row-0) |
| 4.24 | I added a submodule by mistake. How do I take it back? | before it is committed: `Space` on the staged submodule in staging (or `A`, which takes it back with everything else staged). It asks, then the submodule leaves the index and its section leaves `.gitmodules` and `.git/config`; other lines of `.gitmodules` stay, and the folder is a nested repository again. Also for one added with `git submodule add` in a shell. `Space` on `.gitmodules` alone is refused meanwhile: it would leave the submodule without its entry | [README](../README.md#uncommitted-changes-row-0) |
| 4.25 | `Space` on an `[R]` row says the folder is a worktree of another repository. Why can it not be a submodule? | its `.git` is a file that points into the other repository (`git worktree add`, or `--separate-git-dir`): commits, branches and index of the folder are kept there, and a submodule has to be a repository of its own. ghh adds nothing; the diff pane of the row names the repository it belongs to. Instead: a line in `.gitignore`, or `git worktree move` it out of this repository; a fresh clone in its place can be made a submodule (4.23) | [README](../README.md#uncommitted-changes-row-0) |
| 4.26 | I staged a very large file (or thousands of files). Is ghh stuck, and how do I stop it? | no: git stages beside ghh, and the status line says `Staging big.bin… 3 s  Esc: stop` (for `a` also how many files git has taken). The list, the diff and the other views work meanwhile; what needs the index (`Space`, `a`, `A`, a commit, `W`) says `wait, or Esc to stop.` `Esc` in staging stops it: nothing of it is staged and no `index.lock` is left. `q` asks once, the second `q` stops it and quits | [README](../README.md#uncommitted-changes-row-0) |

## 5. Options and files

| # | Question | Answer | More |
|---|---|---|---|
| 5.1 | Where are my settings kept? | `~/.config/ghh/ghh-settings.json`; a repository can override with `.ghh-settings.json` | [settings](SETTINGS.md) |
| 5.2 | How do I keep settings for one repository only? | start once with `--save-local-settings`; the file then keeps updating by itself | [settings](SETTINGS.md) |
| 5.3 | Where is the log? | `/tmp/ghh/logs.txt` unless `--logs <file>` or the `logs` setting says otherwise; `off` disables it | [README](../README.md#logging---logs) |
| 5.4 | How do I get more detail in the log? | `RUST_LOG=debug ghh` | [README](../README.md#logging---logs) |
| 5.5 | How do I see what the app is doing right now? | `D` opens the event log; `D` or `Esc` closes it | |
| 5.6 | How slow was that? | `ghh --stats` prints timings on exit | [README](../README.md#statistics---stats) |
| 5.7 | How do I replay keys for a demo or a test? | `ghh --auto "ARROW_DOWN,ENTER"` or `--auto keys.txt`, with `--auto-delay <ms>` | [README](../README.md#automation) |
| 5.8 | Which version is this? | `ghh --version` | |
| 5.9 | How do I read this FAQ in the terminal? | `ghh faq`; `ghh faq stash` or `ghh faq 3.7` narrows it, `ghh faq -k E` asks what a key does | [README](../README.md#faq-at-the-command-line-ghh-faq) |
| 5.10 | Is there an overview of everything ghh can do? | `ghh features` prints the list with the keys (words narrow it: `ghh features pull`); [FEATURES.md](FEATURES.md) is the same list with a picture of the screen for each | [FEATURES.md](FEATURES.md) |
| 5.11 | Can I change a setting without editing the file? | `O` (or `7`): every setting with its value; `Space` or `Enter` changes it, `+` / `-` step, `Enter` types a number or a text, `d` puts the default back, `/` filters. Used and saved at once, for this repository | [README](../README.md#options-o) |
| 5.12 | A setting in the Options view says `locked`. | it is set in `overrides` of the settings file, which wins over everything; change or remove it there | [settings](SETTINGS.md#override-logic-merge-order) |
| 5.13 | Can I take Options or Undo out of the first line? | `menu.options` / `menu.undo` in the settings (in the Options view: the two lines under Looks). `O` / `7` and `u` / `0` still open them | [README](../README.md#views-1--7-0) |
| 5.14 | I changed a setting in one ghh. Does another ghh on the same repository see it? | within two seconds: it reads the file again and names what it took over in the status line. A size you dragged in that window yourself stays. Editing the file by hand works the same way | [settings](SETTINGS.md#when-settings-are-read-again) |
| 5.15 | How do I get all settings back to their defaults? | in the Options view (`O`): `R`, or the button `Restore default settings` under the list (`Tab`, `Enter`; or a click). It asks first and lists what will change; only this repository, and not what `overrides` forces. `d` does it for one setting | [README](../README.md#options-o) |

## 6. When something looks wrong

| # | Question | Answer | More |
|---|---|---|---|
| 6.1 | The screen is garbled. | `Ctrl+L` repaints it | |
| 6.2 | The graph lines are broken or misaligned. | `ghh --ascii` (or `GHH_ASCII=1`) draws them with plain characters; otherwise try another font | |
| 6.3 | The list is short right after start. | history loads in the background; the status line says so and the rest arrives by itself | [architecture](ARCHITECTURE.md#loading-history) |
| 6.4 | Search did not find an old commit just after start. | it searches what has been loaded so far; search again when loading has finished | [architecture](ARCHITECTURE.md#known-shortcuts) |
| 6.5 | `Ctrl+Backspace` does not clear a field. | most terminals do not report that chord; use `Alt+Backspace` or `Ctrl+U` | [README](../README.md#search-clearing-an-input-field) |
| 6.6 | My terminal is broken after ghh was killed. | run `reset` | |
| 6.7 | "stash list changed outside the app" | another terminal added or removed a stash; press `r` and try again | |
| 6.8 | The help popup is cut off at the bottom. | it scrolls when the terminal is too short for it: `j`/`k`, `PgDn`/`PgUp` (or `p`/`P`), `g`/`G`, or the mouse wheel; the title says so and the right border shows where you are | |
| 6.9 | "Repository changed outside ghh. r: reload" does not go away. | HEAD is not the commit the list was loaded for; `r` reloads. It also goes away when HEAD is back where it was | [README](../README.md#changes-made-outside-ghh-r) |
| 6.10 | `Ctrl+Shift+Enter` in the message editor adds a line instead of saving. | the terminal does not tell `Ctrl+Shift+Enter` from `Enter`; use `Ctrl+S`, or `Esc` and then `Enter` | [README](../README.md#message-editor) |
| 6.11 | Which version of ghh is this? | click `ghh` at the start of the first line: the About popup shows version, build hash and date, author, license and where the source is. From a shell: `ghh --version` (it also prints the path of the settings file). A build hash ending in `-dirty` (`e6b56cb-dirty`) was built from that commit with changes not committed | |
| 6.12 | I closed the terminal window (or killed the tmux pane) with ghh in it. Is it still running? | no: ghh notices that its terminal is gone and ends within a moment, saving the session as `Ctrl+C` does (it never replaces a session another ghh saved). Versions before this fix stayed behind and used a whole processor core: look for them with `pgrep -a ghh` and end them with `kill -9` | [README](../README.md#start-where-you-left) |

## Keeping this file and the help popup in step

The keys above are the ones in `crates/ghh/src/app/features/help.rs`.
When a key is added or changed, change it there, here, and in the
README section that describes the feature.

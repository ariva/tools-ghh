# CHANGES

## v0.4.2 — 2026-12-21

### Summary
Compare, reflog and repositories views, reworked branches views, a conflict editor, cherry-pick, and ready binaries with Homebrew

- ` 7` Breaking Changes
- `41` New Features
- `15` Fixes
- ` 3` Performance
- `13` Other

### Breaking Changes
- Drop the Remote item from the strip and show the remote branches inside the branches view (361f5e9)
- Swap `b` / `B` and `t` / `T` so new branch and new tag need Shift in every view (1dd6eef)
- Move reflog next ref to `N` (1dd6eef)
- Move add repository to `A` (1dd6eef)
- Add a reflog view with the diff of an entry; Options, Undo and Repositories move to `o`, `u` and `i` (21671cd)
- Move the debugger to `Ctrl+J` / `Ctrl+Shift+J` (92cc83d)
- Forget one undo entry with `x` instead of `d` (db04ed1)

### New Features
- Add an extra confirmation dialog on adding files to staging (b63c07b)
- Ask where to push a branch that tracks a remote branch of another name, own name preselected (G-0089) (69aaeb3)
- Add a legend to the branches view (85fc312)
- Open a commit, branch, tag or pull request in the browser from context menus (bdde00e)
- Add a conflict editor to staging (7871372)
- Add a debug log screen on `F12` (285aad0)
- Add a search to the help popups (07fac6c)
- Compare two commits, branches or tags (1a3a01b)
- Add initial version of `install.sh` and a release workflow (f01c97c)
- Search commits by the code (7b279f3)
- Put staged changes into an older commit (4bde61f)
- Show where a line comes from, in commits, uncommitted changes and staging (aba8b06)
- Highlight changed words in diffs (dce5e08)
- Pin and unpin branches and tags with `Space` (edb8f2d)
- Add merge and rebase to the branches and tags views (751ada1)
- Pick lines with `Shift+↑` / `Shift+↓` in staging, discard a hunk or lines with `x` (b7d3655)
- Mark hunks with `J` / `K` in the staging view, as `git add -p` does (b7d3655)
- Add `advanced_git_user` setting that preselects Yes on every confirm question (3c09c70)
- Preserve the open shell upon repository switch (ca4656d)
- Add `!` shell popup running the user's shell on a pseudo terminal (fc2cafc)
- Suggest folders, complete the path with `Tab` and check it while typed in the add repository popup (G-0050) (9d3412d)
- Add repositories view to switch repository without leaving ghh (G-0048) (d37c158)
- Add delete of untracked files in the staging view (6ee5f12)
- Extend stash in the staging view with untracked files and a single file (4415cc3)
- Show hints based on the focused pane (9b2b446)
- Add `D` to delete a commit (92cc83d)
- Add revert of a commit (57073bf)
- Close some undo gaps: new commit, stashes, new branch or tag on the remote, detached `HEAD` (e4bfc73)
- Cherry-pick a commit (0fb0228)
- Add `X` to forget all undo entries (db04ed1)
- Add discard of unstaged changes in the staging view (db0d5a5)
- Add `watch_reload` to track changes made outside ghh (8bf9aef)
- Add `:` keyboard shortcut for some quick actions (753130a)
- Fold untracked folders in staging; `\` changes that in the staging view (4746beb)
- Make folded folders the default (4746beb)
- Show file sizes in diffs (f94b15e)
- Add find-in-diff and find-in-files search bars with match highlight (44702d1)
- Add submodule support to staging (67c2319)
- Restore the file picked in a Files column on the next start (G-0034) (98027b5)
- Add a Remote column to the tags list (8de8eb0)
- Add setting `cherry_pick_committer` (a3e7bc0)

### Fixes
- List a tag and a branch of the same name by their plain names so the tag can be pushed (b015ec7)
- Add possibility to copy/paste text in the message editor (30e2195)
- Make suggestions mouse clickable (0844d6b)
- Fix input held by crossterm, and a main thread that stood still after half an escape sequence (#2) (d89e9df)
- Keep the committer and committer date of the source commit on cherry-pick (a3e7bc0)
- Fix ghh spinning on a closed terminal on macOS (flaky terminal_gone test) (#1) (86e9f2e)
- Display and commit non UTF-8 commit messages correctly: ąčęėįšųūž, 日本語, 🎉 Žygis Ąžuolas / Україна (2f2d593)
- List files with non-ASCII names in the files (c9cb2be)
- Correct stale view keys (d1c0a4a)
- Stop Save from rewriting commits when the edited message has no changes (ca5accc)
- Handle folders without a repository and repositories without a commit (e752808)
- Show context menus in views based on the view's context (a1e85b2)
- Block switching repositories while a push runs or its question is open (1ac7cd5)
- Add extra space before the repository name in the status line (cf2b54a)
- Return intermediate results of a slow search by file to the user for better UI/UX (5dd4738)

### Performance
- Replace the blocking list reload after a rewrite (6c750a0)
- Take the commits to rewrite in edit and squash from `git rev-list` instead of a full history walk (460574c)
- Improve the speed of actions on staging (b658ff5)

### Other
- Add homebrew and brew-install jobs to the release workflow (364b792)
- Rebuild demo images and features (b63c07b)
- Add new and changed demo scenes (85fc312)
- Make four tests pass on macOS (f01c97c)
- Make the tests pass on CI runners and add local CI checks (f01c97c)
- Retake feature pictures and demo film for the Branches view, describe it in the features list (8d3106c)
- Update dependencies ratatui 0.30.2 + crossterm 0.29 + ratatui-image 11.1.0 (05a0cc7)
- Add reflog to the features (5d8e6f7)
- Update install texts in the readme (e66239b)
- Update stats section links in the readme (522195c)
- Update features and regenerate the demo (36ceeb5)
- Store repository settings per file named by directory and path hash (e489fff)
- Refactor groups of settings in the Options view (8de8eb0)

## v0.4.1 — 2026-11-30

### Summary
Views for branches, tags, stashes, undo and options, pull and push from inside ghh, undo for history rewrites, a simpler staging flow with amend and stash, diff panes with line numbers, wrapping and pictures of changed images, earlier messages and names offered again as you type, and large repositories loading improvements

- ` 7` Breaking Changes
- `41` New Features
- `17` Fixes
- ` 4` Performance
- `11` Other

### Breaking Changes
- Replace the staging commit message functionality: `Enter` opens the message editor and commits; the inline message field, `c` and `Alt+Enter` are gone (3a590a1)
- Rebind commit list keys: `m` jumps to the merge (was `t`), `E` moves a commit (was `m`; `E` no longer edits, use `e`), `l` / `L` cycle the list view (was `c` / `C`), `n` / `N` step through search matches (was `n` / `p`) (cd2cd42)
- Change the squash key from `r` to `C`; `r` reloads the repository (f1e7c7c)
- Unify the commit, edit and squash message editors; the editor opens in edit mode by default (1b420c0)
- Switch views with `←` / `→` and the digit keys; collapsing a merge is `Space`, and "unstage all" in staging is `A` (was `u`) (e1eb77a)
- Rebind the merge view of a commit's merge from `M` to `\`; `M` now goes back from the merge jump (da326ea)
- Open the squash and the edit-commit confirm with No preselected: `Enter` no longer confirms them, `y` (or `←` and `Enter`) does (70d68be)

### New Features
- Add a stash action in the staging view: `W` asks for a name and stashes all changes or only the staged ones; new files are taken only when staged (d49e1a8)
- Share the commit list's Files column across different views: stashes, the undo list and the commits in branches / tags list the changed files beside the changes, and a file picked shows only its changes (a5e742f)
- Improve the search popup: `→` at the end of a field reaches its `[ OR ]` and `[ clear ]` buttons, `Tab` walks the popup top to bottom through the file action and the full-history checkbox, `←` / `→` change the file action, and a caution is shown before a file search on a large repository (fccee94)
- Show the diff pane beside the commit list by default; `show_details: false` (or `v`) closes it (641a6d8)
- Add sideways scroll to diff panes: `Shift+←` / `Shift+→` or `(` / `)`, `^` / `$` to the start / end, the sideways wheel (ec0ad15)
- Add line wrapping to diff panes: `~`, setting `diff_wrap` (ec0ad15)
- Add line numbers to diff panes, before and after the change, shown by default: `#`, setting `diff_line_numbers` (ec0ad15)
- Open staging while the history is still loading; only the commit waits (ec0ad15)
- Keep merge views, collapsed merges and every view's search over a reload and a rewrite (G-0028) (a4128fe)
- Give every merge view its own search (7380649)
- Show "Is Merged" in the branches and tags details, coloured like the Merged column (d2e761e)
- Make a mouse double click on a list row press the key of that list: open staging or a merge view, stage a file, pop a stash, switch to a branch, change a setting (42712f3)
- Add undo (`U`) for history rewrites: a squash, an edited commit, a moved commit, an amend, a force-push and a dropped stash (G-0014) (70d68be)
- Add mouse wheel scrolling in the message editors: it moves the cursor a line (70d68be)
- Add `G` / `End` in the info and patch panes to go to their end (70d68be)
- Add input history: earlier commit messages, branch names and tag names are kept per repository and offered again, with `↑` / `↓`, `Alt+p` / `Alt+n` and `Tab` completion (G-0021) (a5e78e0)
- Show image files as pictures in the diff: before and after side by side, as coloured half blocks in any terminal and as the real picture in kitty and Ghostty, with an `image_preview` setting (G-0020) (da326ea)
- Add `b` and `t` in the commit list to make a branch or a tag at the selected commit (da326ea)
- Add `m` in staging to amend the last commit with the staged changes, without a message; asks first, `U` undoes it, and `commit_mode` makes `Enter` do it (c748f7d)
- Offer a force-push, with a lease, when a push is refused because the remote has other commits; `force_push` settings for the offer, the main branch and tags (c748f7d)
- Show size and date of a binary file in a diff, before and after (c748f7d)
- Add an Options view (`O`, `7`): every setting shown and changed inside ghh, with a button to restore the defaults (37196a4)
- Add `menu` settings to leave Options and Undo out of the first line (37196a4)
- Reload settings when another ghh or an editor changes the settings file (37196a4)
- Add line cut, copy, paste and move to the message editor, and a help popup for its keys (6a7e560)
- Restore the last session of a repository on start (G-0016) (3450d4e)
- Add pull (`F`) into the current branch (G-0015) (05461a8)
- Add a soft reset of the branch to a commit (G-0015) (05461a8)
- Add an About popup (G-0015) (05461a8)
- Allow pushing only some commits of the current branch (d85491d)
- Add a menu of views in the first line (e1eb77a)
- Add screens to manage branches and tags (e1eb77a)
- Add undo of branch and tag changes (e1eb77a)
- Add a watch for changes made to the repository outside ghh (f1e7c7c)
- Add `ghh faq` command (0b6fbeb)
- Split the changed files into a separate Files column beside the diff (1455fc3)
- Make the diff view windows resizable, with a `splits.files_pct` setting (1455fc3)
- Add an "Uncommitted changes" row (de36f08)
- Add a key to go back to the commit the merge jump started from: `M` (cd2cd42)
- Add `p` / `P` to page the list like `PgDn` / `PgUp` (cd2cd42)
- Group the help popup into sections (cd2cd42)

### Fixes
- Make a file search jump correctly into the found file in the diff view: the file is picked and underlined in the Files column of each commit found; `/README.md` is a path from the top, a pattern without the leading `/` (`README.md`, `docker/README.md`) is found in any folder, and case does not count (b7e5e32)
- Fix the search restore: a start no longer runs the last search again (a file search takes seconds to minutes on a large repository); what was typed is back in the search popup, and the setting `restore_search` runs it on start (b7e5e32)
- Drill into nested merges correctly: inside a merge view `\` opens the merge inside the view that brought the commit in, one level down with each press, and `m` jumps to it (225a7dc)
- Give every view its own status line: what the commit list said is back after a look at another view (79150ec)
- Stop ghh outliving its terminal: a closed window or a killed tmux pane no longer leaves a ghh behind that uses a whole processor core (de5fa84)
- Open the stash view and staging in a bare repository instead of failing (ec0ad15)
- Keep text diffs cached when the diff pane size changes and reload only diffs with pictures (ace1095)
- Select the file under a mouse click in staging (70d68be)
- Fix scrolling down in the debugger after jumping to the oldest event, and draw its help popup (70d68be)
- Stop the help popup from crashing on a very narrow terminal (70d68be)
- Stop `Ctrl+V` from acting as `v` where nothing can be pasted (70d68be)
- Limit a search started in a merge view to the commits of that view (e70712c)
- Make the help popup scrollable when it is taller than the terminal (cc1a41e)
- Fix staging view pagination (74b0b7a)
- Cap mouse wheel bursts at one page (3779daf)
- Stop the diff view scroll at the last line (ae25158)
- Stop the merge view key from stacking the same merge drill view when pressed again (d99115f)

### Performance
- Do not block the main thread when a file search is executed: on a large repository it runs in the background, the status line says so and `Esc` stops it (fccee94)
- Add a gitoxide commit reader (b91ec9f)
- Improve load speed on huge repositories: the newest commits are shown at once on a first start, while git orders the whole history (ca2d88f)
- Move commit stats and diff reads off the UI thread; the diffs around the cursor are read ahead (`preload_diffs`) (fedfc96)

### Other
- Update the features and README docs (1356925)
- Add the stats for nerds doc (e0591c5)
- Update the intro section of the README (21c1555)
- Add more tests: undo, branches, tags, remotes, staging, stashes, the commit list, help and the debugger (70d68be)
- Refactor code: comments over the whole crate and comment rules in the coding style (70d68be)
- Describe each feature in FEATURES.md (b763404)
- Regenerate the screenshots with `just demo` (b763404)
- Update docs and demo for the new keys (cd2cd42)
- Add demo app generation (5db570b)
- Add top menu and support section to the README (c024e26)
- Use `thiserror` instead of the `anyhow` crate (4dc7978)

## v0.4.0 — 2026-10-31

### Summary
First release as ghh: a terminal UI for browsing, searching and rewriting Git history

- `14` New Features
- ` 1` Other

### About
`ghh` (git handy helper) is a keyboard-driven terminal program for one Git repository at a time. It shows history as a commit graph, answers "what changed here and which pull request brought it in", and makes the common rewrites — a message, an author, a squash, moving a commit — a matter of a few keys, each asked about first. It was developed as `git-handy-helper` and is published under the name `ghh` from this version on. Install: `cargo install --git https://github.com/ariva/tools-ghh tool-ghh --locked`; run `ghh` in a repository, or `ghh <path>`.

### New Features
- Show history as a commit list with three views: focused (gitk-like), graph and simple (8330eff)
- Show the details and the diff of the selected commit in panes beside and under the list, resizable with the mouse (8330eff)
- Drill into a merge to see only what it brought in, and collapse merged branches (8330eff)
- Jump to the merge (pull request) that brought a commit to the main line (8330eff)
- Search by text, hash, message, author, date range, file, branch and tag, with suggestions (8330eff)
- Edit a commit's message, author or date (8330eff)
- Squash commits into one, with a message editor (8330eff)
- Move a commit up or down (8330eff)
- Stage files and commit (8330eff)
- Browse stashes: view, apply, pop and drop (8330eff)
- Add a context menu on a commit: copy hash, author, message, changed files or patch (8330eff)
- Add a help popup for every screen and an event log for debugging (8330eff)
- Keep per-repository settings in `~/.config/ghh/ghh-settings.json`, with an optional `.ghh-settings.json` in the repository (8330eff)
- Add `--stats` for timings, `--logs` for a trace log and `--auto` for replaying keys (8330eff)

### Other
- Import git-handy-helper as ghh (8330eff)

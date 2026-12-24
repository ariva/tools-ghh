# GIT Handy Helper
[Install](#install) · [Support](#buy-me-pizzacoffeetea) · [Views](#views-1--6) · [Find PR merge](#find-the-pr-merge-of-any-commit-m) · [Move commit](#move-a-commit-up-or-down-e) · [Files column](#changed-files-beside-the-diff) · [Uncommitted changes](#uncommitted-changes-row-0) · [Outside changes](#changes-made-outside-ghh-r) · [Branches and tags](#branches-and-tags-b-t) · [Compare](#compare-two-commits-or-branches) · [Message editor](#message-editor) · [Stashes](#browse-stashes-s) · [Reflog](#reflog-6) · [Start where you left](#start-where-you-left) · [Shell](#shell-) · [Search in a merge view](#search-inside-a-merge-view) · [File search](#file-search-on-a-large-repository) · [Search by code](#search-by-code) · [Search](#search-clearing-an-input-field) · [Search in the help](#search-in-the-help-) · [FAQ command](#faq-at-the-command-line-ghh-faq) · [Documentation](#documentation) · [Debug log](#debug-log-f12) · [Logging](#logging---logs) · [Automation](#automation) · [Some stats](#ghh-on-the-linux-kernel-some-stats) · [All Features](docs/FEATURES.md) · [License](#license)

`ghh` (git handy helper) is `gitk` on steroids, in the terminal, and faster:
a keyboard-driven UI, responsive within milliseconds, for browsing,
searching, analyzing and rewriting Git history. It shows the commit graph
with merged branches you can collapse or drill into, the diff of any
commit, and, in one key, the merge (pull request) that brought a commit to
the main line. It rewrites history too, always asking first: edit a
commit's message, author or date, squash commits, move a commit up or
down. It also stages, commits and browses stashes.

**An investigative tool for complex searches.** When you need to find out
who changed what, when and where, press `/` and narrow history down by any
combination of quick text, hash, message, author, date range, file, branch
and tag. `n` / `N` walk through the matches, `z` leaves only the matches on
screen, `Z` drops the search.

**Undo for the complex things.** A squash, a moved commit, an edited
author or date, a pull that rebased, a deleted branch or tag, a commit, a
popped stash, a first push: `U` undoes
the newest change, and the undo list (`u`) undoes any recorded change, in
any order, also after a restart.

**One of the fastest Git tools around, also on large repositories.** Every
key is answered within milliseconds, on a history of a million commits
too. The Linux kernel, 1.5 million commits: first page in ~50 ms, the whole
history in a few seconds, and you work while it loads. More numbers:
[ghh on the Linux kernel](#ghh-on-the-linux-kernel-some-stats).

![ghh on a made-up repository: the commit list and its diff pane with the changed words of a line and a text found in it, m to the PR merge, the merge view, search and filter, stashes, branches and tags with one pinned, two branches compared, a pull that rebases, moving a commit, a cherry-pick, a revert and the delete of that commit, the undo list, the options, a switch to another repository, staging with a commit, a fixup, a fix put into an older commit and a stash, two conflicts resolved side by side, a changed picture](docs/assets/demo.gif)

**Every feature with a picture: [docs/FEATURES.md](docs/FEATURES.md).** At
the command line: `ghh features`.

## ghh on the Linux kernel (some stats)

The Linux kernel repository: 1.5 million commits, 20 years, a 6.7 GB
pack. ghh opens it like any other.

- **The list is there at once.** The first commits are on screen in about
  50 ms. You scroll and read commits and their diffs while the rest
  streams in; a search, and the jumps that need the whole history (`G`,
  `m`), wait for it.
- **All 1,509,132 commits in 5.9 seconds**, graph included.
- **Every commit of one author in 80 ms**: 47,443 matches out of 1.5
  million; `n` / `N` walk them, `z` shows only them.
- **`G` goes to commit 1,509,132**, the first one, from 2005 — 17,291
  files, 6.7 million lines added — and it opens; pick a file in the
  Files column and its part of the diff is there, with line numbers.

![ghh on the Linux kernel: the status line says "Full history loaded in 5.89s: 1,509,132 (1.5M) commits"](docs/assets/linux/ghh_linux_load_repo.png)

| A search over 1.5 million commits: 47,443 matches in 80 ms | The last row: the first commit of 2005, 17,291 files |
|---|---|
| ![The status line after a search by author: "Search: 47443 matches in 80 ms"](docs/assets/linux/ghh_linux_search.png) | ![Row 1,509,132 of the list, Linux-2.6.12-rc2: 17,291 files, 6,718,755 lines added; the file CREDITS picked in the Files column, its diff with line numbers](docs/assets/linux/ghh_last_commit_view.png) |

Measured on my machine from 2021, an Intel Xeon W-1290 (10 cores), disk
cache warm, git's commit-graph in place. Your numbers will differ; the
shape will not. Every number, memory and binary size included, on four
repositories: [docs/STATS-FOR-NERDS.md](docs/STATS-FOR-NERDS.md).

## Buy me Pizza/Coffee/Tea
* Like what I do? GHH is free and stays free. If it saved you time or allowed you to be more productive, you can support the next release: **[Buy me a coffee ☕](https://buymeacoffee.com/ariva)** — or scan the code.

<p align="center"><a href="https://buymeacoffee.com/ariva"><img src="docs/assets/bmc_qr.png" alt="Buy me a coffee — QR code" width="140"></a></p>

## Support
* Have a question, found a bug, or want to suggest a feature? Send me a message: **arunas.work.hg [ AT ] [g] [m] [a] [i] [l] [.] [c] [o] [m]**.

## Install

There are ready binaries for Linux (x86_64, arm64) and macOS (Apple
silicon, Intel); nothing is built on your machine. `git` must be
installed: ghh calls it. 

On another system or if you want **the latest** changes: build
[from the source](#from-the-source).

### Homebrew (macOS, Linux)

```sh
brew install ariva/tap/ghh
```

#### Upgrade:

```sh
brew upgrade ariva/tap/ghh
```

Write the whole name, `ariva/tap/ghh`: Homebrew loads a formula of a tap
that is not its own only when it is trusted, and installing by the whole
name trusts this one formula. Later: `brew upgrade ariva/tap/ghh` for a
new version, `brew uninstall ghh` to remove it.

### Install script (Linux, macOS, no root)

```sh
curl -fsSL https://raw.githubusercontent.com/ariva/tools-ghh/main/install.sh | sh
```

It takes the binary of the latest release for your machine, checks its
SHA-256 sum and puts it at `~/.local/bin/ghh`. When that folder is not on
your `PATH` it prints the line to add. The same command again brings a
new version. Another folder:

```sh
curl -fsSL https://raw.githubusercontent.com/ariva/tools-ghh/main/install.sh | GHH_INSTALL_DIR=~/bin sh
```

To remove it, delete the file.

### By hand

The [latest release](https://github.com/ariva/tools-ghh/releases/latest)
holds a `ghh-<version>-<target>.tar.gz` per machine and `SHA256SUMS`.
Unpack yours and put the `ghh` in it on your `PATH`.

### From the source

Rust 1.100.0 or newer is needed (with `cargo`): [how to install Rust](https://www.rust-lang.org/tools/install). Check yours with `rustc --version`; `rustup update` brings it up to date.

It builds the binary from the source and installs it to `~/.cargo/bin/ghh` (or `$CARGO_HOME/bin` if set).

```sh
cargo install --git https://github.com/ariva/tools-ghh tool-ghh --locked   # from GitHub, no checkout
```

In a checkout, for development, use `just install` (requires `just` to be installed):

```sh
just install                # from a checkout: cargo install --path crates/ghh --force --locked
```

The Cargo package is `tool-ghh`; the binary is `ghh`.

## Repository path

By default `ghh` opens the repository in the current directory. A folder
inside a repository opens that repository, the same as its root.

Two switches for a run that must not mix with your own use of ghh (a
test, a script, a look into somebody's repository):

- `--no-save`: ghh writes none of its own files in this run: no entry
  in the list of repositories, no session, no settings, no input
  history. All of them are read as always. The status row says
  `[no-save]` beside the repository's name. Git actions act as always,
  and what guards them is still written (the undo journal, the state
  of an unfinished cherry-pick or pull). In the Repositories view `a`
  and `x` answer `The list cannot be written: ghh runs with --no-save`.
- `--config-dir <DIR>`: the settings file, the settings files of the
  repositories (`<DIR>/repos/`) and the list of repositories are read
  from and written to `<DIR>` instead of `~/.config/ghh` (on Windows
  `%APPDATA%\ghh`). The session stays in the repository.
Pass a path directly, like any editor:

```sh
ghh ~/dev/some-repo
```

`--path <dir>` (and its alias `--repo`) remain supported for existing scripts;
passing both the positional path and `--path` is an error.

## Views (`1` … `6`)

The first line of the screen lists the views, each with its key; the key goes
straight to the view, from any of the others. `→` and `←` go to the next and the previous one,
around both ends, and a mouse click on a name in that line goes there too.
(In a [comparison](#compare-two-commits-or-branches) the arrows go between its two sides.)

```text
│ ghh │ 1 List  2 Branches  3 Tags  4 Staging  5 Stashes  6 Reflog  i Repos  u Undo  o Options  │  …keys of the pane that has the focus…
```

The keys named after the views are those of the pane that has the focus.
In the list of a view they are the keys of the view. With `Tab` (or a
click) in another pane — the files, the diff, the commit info, the commits
of a branch — the line names what that pane does (`/: find in the diff`,
`:: go to line`, `.: menu`, …) between `h/?: help` and the ways out (`Tab`,
`Esc`, `q`). The keys of the view that still work from there (`e` on the
selected commit, `f`, the digits) are not repeated; `h` lists them all.

| Key | View | Also |
|---|---|---|
| `1` | commit list | `Esc` from the others |
| `2` | branches: local and remote, two lists behind one name | `b` |
| `3` | tags | `t` |
| `4` | staging | `s`; `Enter` on row 0 of the commit list |
| `5` | stashes | `S` |
| `6` | reflog: where HEAD or a branch has been, and the ways back | |
| `i` | repositories: open another one in this ghh | |
| `u` | undo list: every recorded change | |
| `o` | options: every setting, changed there | |

`7`, `8`, `9` and `0` are keys of no view.

Branches is two lists, local and remote. The title of the list names both,
the one on screen in brackets, each with its count:
`┌ [Local 4]  Remote 12 · Local branches · sort: updated ─`, the list on
screen named in words after the two names. `2` or `b` pressed inside
Branches shows the other one, and so does a click on its name in that
title. From another view `2` / `b` always open the local ones. `→` and `←` go through both: List, Local, Remote, Tags.
A pane too narrow for all of it drops the counts first, then the words; the two names stay.

- Every view has its own status line (the last row of the screen): what
  the commit list said — `Full history loaded in 5.89s: …`, the result of
  a search — is there again when you come back from another view, and so
  is what that view said. What the list has to say while another view is
  open (the history finished loading, the session was restored) waits for
  the list. What is only about the selected row (`Pinned x.`, `x is not
  marked any more.`) goes when you move to another row or view. Notices
  that concern every view stay everywhere: a change made
  outside ghh, a pull not finished, a fetch or push that is running.
- The line starts with the program's name; a click on `ghh` opens the
  About popup: full name, version, build hash and date, author, license,
  where the source and the settings file are. Any key or click closes it.
- The view on screen is highlighted in that line.
- The letters work from every view too, not only from the commit list:
  `b`, `t`, `s`, `S`, `o` for the options, `i` for the repositories and `u` for the undo list. `U` undoes the newest
  change, `-` switches to the previous branch and `f` fetches, from every
  view. In staging "unstage all" is `A` (it was `u`).
- After the views come the keys of the pane that has the focus, most used first.
  They are shown whole or not at all: on a terminal too narrow for all of
  them the line ends in `…›`. `>` or a click on it shows the next ones,
  `<` or a click on `‹…` the ones before. `h` lists every key in any case.
- Below 110 columns the views are their keys with only the current one named
  (`1 List 2 3 4 5 6 i u o`), which leaves the room to the keys. All of them stay
  clickable.
- Options, Undo and Reflog can be left out of that line (`menu.options`,
  `menu.undo`, `menu.reflog` in the settings, or the three lines under Looks in the
  Options view). Their keys still open them — `o`, `u`, `6` —
  the arrows step over them, and a view left out is named in the line for
  as long as it is open.
- Leaving a view by its key is the same as leaving it with `Esc`.
- A digit is text, not a view, wherever you type: the branches filter, a
  name or message popup, the message editor, search. Popups, the squash
  picker and move mode have to be answered or left first; arrows and
  clicks on the first line do nothing there either.
- In the commit list `←` / `→` used to collapse and expand a merge; that is
  `Space` now, the arrows change the view.
- `4` waits for the history like `s` does: while it is still loading the
  status line says so and the view stays.

## Find the PR merge of any commit (`m`)

Press `m` on any commit to jump to the merge that brought it onto the mainline —
for GitHub-style flows that's literally the "Merge pull request #NNNN …" commit.
The Details pane also shows it as a `Merged:` line without jumping. This is the
classic "which merge brought this commit in" problem (`git-when-merged` in tool
form); neither gitk nor guitar has it built in.

**The insight:**

```text
main (first-parent chain):  M3 ── M2 ── M1 ── M0(root)
                            │
                            ╰─ M2 = "Merge pull request #69541..."
                                  ╲
                                   c1 ── c2 ── C (your commit)
```

The PR-merge of commit `C` is the **oldest commit on the first-parent chain of
HEAD that has `C` as an ancestor**. The first-parent chain is the mainline as
merges see it; the first chain commit that "contains" C is exactly the merge
that brought it in.

**The algorithm** (`compute_merge_points` in `crates/ghh/src/git/graph.rs` — one pass,
answers it for ALL commits at once):

1. Walk `parent_indices[0]` from HEAD → mark the mainline chain (bitset).
2. Iterate chain commits **oldest → newest**; from each, flood-fill ancestors
   through *all* parents, stamping `merged_via[commit] = that chain commit` —
   skip already-stamped commits (they were reached by an older mainline point
   first, which is the correct answer).
3. Done: `merged_via` maps every commit to its introducing mainline commit.
   O(commits + edges) — one ~50–100 ms pass on a 568k-commit repo, computed
   lazily on first use, cached until reload.

`M` goes back to the commit `m` jumped from, so you can look at the
merge and return. Each press goes one jump back, also over the jumps from
a line to [the commit that wrote it](#where-a-line-comes-from-enter-on-a-line).

`m` works from any view: drill scopes are exited, an active filter is dropped,
and collapsed branches are expanded when the merge lives outside them (the
status line says which). Commits on the mainline itself report "committed
directly". Pairs well with `Enter` (drill into everything that PR brought) and
`[` `]` `{` `}` topology jumps.

A pull request often has merges of its own (on linux nearly every one
does). Inside a merge view both keys look in the view first:

| Key, inside a merge view | On a commit a merge inside the view brought in | On a commit of the view's own line |
|---|---|---|
| `\` (or `Shift+Enter`) | opens that merge: one level down, the cursor stays on the commit. The title shows the way: `Commits ▸ ebb7a8dc (50) ▸ 889dd444 (5)` | nothing below: `Already showing the merge of this commit` |
| `m` | jumps to that merge row, in the view | jumps to the header row, the merge of the view; `m` there leaves the view for the merge on the mainline |

So `\` goes down a level with each press and `Backspace` comes back up;
`m` climbs a level with each press and `M` returns. Outside a merge
view both mean the merge on the mainline, as before.

## Where a line comes from (`Enter` on a line)

In the diff pane of the commit list, mark a line and press `Enter`: ghh
goes to the commit that wrote this line before, picks the file there and
marks the line. `Enter` again goes further back, `M` returns a step a
press, to the same line.

```text
┌ Commits ───────────────────────────┐┌ Diff: 87093bc ───────────────────┐
│        2 ● 932da2b search: fi…     ││   4   4  let line_4 = 4;         │
│>       3 ● 87093bc tune limits     ││▌  5     -let limit = 50;         │
│        4 ● f94d1ff add parser      ││       5 +let limit = 100;        │
└────────────────────────────────────┘└──────────────────────────────────┘
 ghh  |  f94d1ff wrote this line. Enter: further back  M: back
```

| Key (focus in the diff pane) | What it does |
|---|---|
| `Shift+↓` / `Shift+↑`, or a click on a line | marks a line (`▌`) |
| `↑` / `↓`, `k` / `j` | while a line is marked: mark another one. Without a mark they scroll |
| `Enter` | to the commit that wrote the marked line before. Without a mark `Enter` opens the merge view, as in the list |
| `M` | back to where the last jump started |
| `Esc` | stops the search while git works, else takes the mark off, else the focus goes back to the list |

- An added line that took the place of a removed one leads to the commit of
  the removed one. A line that has nothing before it says so: `This line is
  new in f94d1ff: nothing before it.`
- The menu of a diff (right click) has "Show where this line comes from"
  for the line under the mouse: in the commit list, on the "Uncommitted
  changes" row and in staging. From staging it goes to the commit list.
- A commit that the view does not show is shown all the same, as with `m`:
  merge views are left, a filter is taken off, and the status line says so.
- git looks for the commit (`git blame` of the one line) while you go on. It
  takes 0.1 to 6 seconds on the Linux kernel. When you have moved to another
  commit by then, the status line names the commit and the cursor stays.
- A renamed file is followed, and the status line gives its old name. Only a
  line that was changed in the same commit that renamed its file counts as
  new there: the diff shows such a file as deleted and added.

## Move a commit up or down (`E`)

Press `E` (Shift+e) on a commit, slide it with `↑`/`↓` (live preview, git untouched), `Enter`
to apply, `Esc` to cancel. Applying asks for confirmation: it **rewrites history** —
every commit from the lowest moved row up to HEAD gets a new hash (force-push needed
if already pushed).

- Runs a real `git rebase -i` with a scripted todo (`crates/ghh/src/git/reorder.rs`), with
  `--committer-date-is-author-date` so rewritten commits don't all get "now".
- **Conflict:** the rebase stays in progress and a popup offers to resolve the
  files ([here](#resolve-conflicts) or in your editor) — to continue, once none
  is in conflict —, to abort (the old history is restored) or to decide later. After the last file it comes
  back by itself; `E` reopens it too. Plain `git rebase
  --continue` / `--abort` in a shell works too.
- Limits: only commits above the newest merge on the current branch; clean working
  tree required; not inside a drill view or search filter.

## Put staged changes into an older commit (`A`)

A fix that belongs to a commit further down: stage it, select that commit in the
commit list and press `A` (Shift+a) — or `.` / a right click, "Put the staged
changes into this commit…", there while something is staged.

- ghh names the commit and how many commits above it get a new hash, with Yes
  preselected. The commit keeps its message, author and dates. When the remote
  already has it, the question is a **DANGER** one with No preselected: the next
  push must be forced.
- Your files are not touched, nor is what is not staged. The new commits are made
  beside the old ones and the branch moves at the end, so nothing can stop
  half-way; each commit has the content `git rebase --autosquash` gives it.
- A change that does not fit there — a later commit changed the same lines, or
  added the file — is refused before the question, and the commit in the way is
  named: `Does not fit into 932da2b: 87093bc "tune limits" changed limits.rs after
  it. Nothing done.` Often that is the commit it belongs to.
- Merges above the commit are kept. A merge itself takes no changes.
- `U` takes it back, with the changes staged again.
- No git hook runs, and the rewritten commits lose their signatures, as with edit
  and squash.
- For the last commit `m` in staging does it too (with hooks and signing).

## Delete a commit (`D`)

Press `D` (Shift+d) on a commit in the commit list — or `.` / a right click, "Delete
commit…". ghh asks, naming the commit and the branch, with No preselected;
Yes drops the commit from the branch: its changes are gone and every commit
above it is applied again and gets a new hash.

- The question is a plain one while the commit is only local. When the branch
  on the remote already has it (`origin/main`), it is a **DANGER** question and
  says that the next push must be forced.
- `U` brings the commit back (one undo entry, `Deleted <commit>`).
- The same rebase as a move, with the commit left out of the todo. **Conflict**
  (a later commit builds on the deleted change): the popup of a move:
  resolve, continue, abort (the old history is restored) or decide later; `E`
  reopens it.
- When it cannot, the status line says why: a merge commit or a commit at or
  below the newest merge, a commit of another branch, the only commit, an
  operation in progress (pull, cherry-pick, revert, merge), uncommitted changes
  of tracked files. Works inside a merge view and a filtered list.
- The setting `delete_commit: false` ("D deletes a commit" in the Options
  view) switches the key and the menu entry off.

Related keys: `v` hides / shows the diff pane (shown at first; setting `show_details`), `l` / `L` cycle the list view forward / back.

## Changed files beside the diff

With the diff pane open (`v`) the changed files have their own column left of
the diff:

```text
┌ Commit Info ────────────────────────────┐
│ Hash, Author, Date, Message             │
├ Files [3] ──────────┬ Diff: abc123 ─────┤
│>All files           │ @@ -1,4 +1,6 @@   │
│ M README.md +1 -0   │ +line             │
│ M .../route.py +4 -2│ -line             │
│ A notes.txt +9 -0   │                   │
└─────────────────────┴───────────────────┘
```

- `All files` (shown when the commit changed more than one file): the whole
  diff. The file you are scrolled into is highlighted in the column.
- Click a file: the diff pane shows the changes of that file only, and its
  title names the file. Click `All files` to get everything back, at the file
  you were on.
- After a File search (`/`) the file it found is picked for you on every
  commit the cursor comes to, also with `n` / `N`: the diff pane shows that
  file at once. `All files` is one row up; it stays until the cursor moves
  to another commit. A file searched by the name it had before a rename is
  not picked.
- While a diff is being read the column says `Loading...` and Commit
  Info says `Changes: loading...`; `Files [0]` means the diff was read and
  has no files.
- The same column is left of the changes in the Stashes view, in the undo
  list and under the commits in Branches / Tags, with the same keys, mouse
  and width.
- By keyboard: `Tab` to the column (border turns yellow), then `j`/`k`,
  `p`/`P`, `g`/`G` move the pick. The wheel over the column moves it one row
  at a time.
- On row 0 a changed file carries `s` (staged, green) or `u` (unstaged, red)
  after its status letter, same colours as the staging screen; an untracked
  file shows a grey `?` instead of a status, as in `git status`.
- A path too long for the column keeps its end, the file name. Drag the
  border between the column and the diff to make it wider or narrower; drag
  the border under Commit Info to change the heights. Both are saved on quit
  (`splits.files_pct`, `splits.diff_info_pct`, see
  [settings](docs/SETTINGS.md)).
- Every view resizes the same way: drag the border between its list and
  the pane beside it, between two panes on top of each other, or the top
  of the bottom pane. Each view keeps its own sizes — the commit list (with
  squash and move), staging, stashes, branches and tags, undo — and they
  are saved on quit and restored next time (`splits.staging`, `.stashes`,
  `.refs`, `.undo`, `.compare`).
- `v` hides and shows the panes beside a list, and each view remembers
  its own answer: the commit list (`show_details`), local branches, remote
  branches, tags, undo, options, repositories and reflog (`side_panes`). Hiding
  them in one changes none of the others; the answer is kept while you
  move between views and saved on quit.
- One rule for the keys in every view with more than one pane: `j`/`k`,
  `PgUp`/`PgDn`, `p`/`P`, `g`/`G`, `Home`/`End` act on the pane that has
  the focus; `Tab` moves the focus. (In stashes `p` is pop.)
- A line longer than the pane, and line numbers: the same keys in every
  view with a diff (commit list, staging, stashes, branches and tags,
  undo), from whichever pane has the focus.

  | Key | What it does |
  |---|---|
  | `Shift+←` / `Shift+→`, or `(` / `)` | move the diff sideways, 8 columns a press; it stops where the longest line on screen ends. The border under the pane says from which column it shows (`‹ col 25`). The sideways wheel, or `Shift` with the wheel, does the same |
  | `Shift+Home` / `Shift+End`, or `^` / `$` | to the start / the end of the lines (`^` not in the branches views: there it sets what a branch tracks) |
  | `~` | wrap long lines instead: a line goes on in the next rows, each marked `↪` at its start; nothing is cut and nothing moves sideways. Setting `diff_wrap` |
  | `#` | hide / show the line numbers before each line: in the file before the change and after it. A removed line has only the first, an added line only the second. Setting `diff_line_numbers` |

  Line numbers are on at first, wrapping is off; both are kept, and
  both are in the Options view (`o`, group Looks). Another commit or file starts at the first column
  again. Scrolling stays by line: a wrapped line is never started in its
  middle. The numbers are not text: a selection by the mouse leaves them
  out. Pictures are not moved or wrapped.
- The words that changed are marked in the same views: a removed line
  and the added line that took its place keep their red and green, and
  what differs between them stands on a darker ground. Lines are compared
  in the order of their block, the first removed with the first added. A
  line without a partner has no marks, nor have two lines with little in
  common, lines over 1000 bytes, blocks of more than 200 changed lines,
  and a diff folded with `z`. Switched off and on in the menu of the diff
  (right click, or `.` in its pane) and in the Options view; setting
  `diff_changed_words`.
- Where a line comes from: see [the section below](#where-a-line-comes-from-enter-on-a-line).
- Find a text inside the diff, in the same five views:

  | Key | What it does |
  |---|---|
  | `/` with the focus in the diff pane, or `Ctrl+F` from any pane | opens the find bar on the lower border of the diff pane. Every occurrence is marked while you type and the pane goes to the first one from where it stands. `Enter` keeps the search, `Esc` puts back what was there before; `↑` / `↓` bring back earlier searches |
  | `n` / `N` with the focus in the diff pane, or `]` / `[` from any pane | to the next / the previous match, around the ends (the bar says "went on from the top"). A match past the right border moves the diff sideways |
  | `z` with the focus in the diff pane | only the lines with a match, two lines around each, the header of their file before them and `⋯ 164 lines` where lines are left out; the line numbers stay those of the file. `z` again: all lines, at the line the pane was at. As `z` in the commit list shows only the commits found |
  | `Z` or `Esc` with the focus in the diff pane | drops the search; the bar goes. The next `Esc` is the view's own (the focus back to the list) |
  | `:` with the focus in the diff pane | the go bar on the lower border: type a line number, `Enter` shows that line of the file under the top of the pane (the new side; a removed line by its old number). A line the diff does not show: the last shown line before it, and the status line says which. `Esc` closes the bar |
  | `.` in the diff pane, or a right click on it | the menu, with the search first (see the menus below) |

  Small letters find either case; a capital letter in the text makes
  case count. The bar says how many matches there are and which one is
  the current (`match 3 / 17`), in red when there is none; the Files
  column says how many each file has. The search stays while you go
  through commits, stashes or files: it is counted again for each diff.
  In the other panes `/`, `n` and `N` keep their meaning (in the commit
  list: the search of the commits).
- Find a file in the list of files, in the same five views (the Files
  column beside a diff, the file list of staging):

  | Key | What it does |
  |---|---|
  | `/` with the focus in the files pane | opens the find bar on the lower border of that pane. The first file whose path has the text is picked while you type, and the part found is marked in every path. `Enter` keeps the search, `Esc` puts back the search and the pick from before; `↑` / `↓` bring back earlier searches |
  | `n` / `N` | to the next / the previous file found, around the ends |
  | `z` | lists only the files found (`Files [3 / 15]`), with "All files" kept on top; the keys and the mouse then move through those. `z` again: all files |
  | `Z` or `Esc` | drops the search; the bar goes. The next `Esc` is the view's own |

  Small letters find either case, a capital letter makes case count, as
  in the diff. The bar says how many files have the text, in red when
  none has. The search is over the whole path, also the
  folders a narrow column cuts off: then the `.../` of that row is
  marked, and the file headers of the diff (`diff --git`, `---`, `+++`)
  show the part found in the full path. Without a search kept, `n`, `z` and `Z` keep the meaning
  they have in the view.
- A menu on every file and every diff: `.` with the focus in the pane,
  or a right click (on a file: the menu is about the file under the
  mouse, the pick stays where it is). An entry that can do nothing here
  is left out. Every menu is in sections; the line above a section names
  it (`── copy ──`, `── search ──`, `── rewrites history ──` above the
  red entries of the commit list). A menu taller than the terminal
  scrolls with the cursor and the mouse wheel; `↑ more` and `↓ more`
  say where the rest is.

  | Menu | Entries |
  |---|---|
  | a file | Copy relative path (from the root of the repository), Copy full path, Copy file name; Copy diff of this file (its part of the diff that is shown; in staging the diff of that row, also when the pane shows another file) and Copy all diff changes (all files; also on "All files"), each only while there is a diff to copy; in staging instead Copy all staged changes / Copy all unstaged changes (`git diff --cached` / `git diff`: a binary file is one line, "Binary files … differ", and untracked files are not in them). A copied diff has the words ghh shows for a binary file (size, date) and never the picture of an image; Find this file in history (the commit list, searched for the commits that changed the file); Show only this file / Show all files (Files column); Stage / unstage, Discard changes, Delete (staging; the second only on a file with changes that are not staged, the third only on an untracked file or folder); Open in editor (`$VISUAL`, then `$EDITOR`, with the file of the working tree: ghh gives the terminal to the editor and takes it back when the editor ends); then the search of the files |
  | a diff | the search of the diff; Copy path:line for the line under the mouse (`src/app.rs:120`; with `.` the marked line, or the first one shown); Show where this line comes from, for the same line (commit list and staging); Copy diff of this file when the diff has several files; Copy all diff changes, the whole diff of the selected stash, entry or commit (not only the lines a search with `z` leaves, and without the line numbers); in the commit list the copy entries of the commit, "Copy diff/patch" among them |
  | a commit in the list | as before, and the search of the commits |

  Each search block has "Find…" and, while a search is kept, next,
  previous, only the matches / all, and drop: what `/`, `n`, `N`, `z`
  and `Z` do.
- A text file in a diff has a line with its size under its header, before
  and after and the difference:

  ```text
  diff --git a/src/app.rs b/src/app.rs
  index d8649da..3e75765 100644
  size 12.4 KB → 12.9 KB (+512 B)
  ```

  A new file: `size 12.9 KB (new)`; a deleted one: `size 12.4 KB
  (deleted)`; `(same)` when only the content changed. Where the version
  after is the file on disk (not staged, untracked) the line ends with
  when it was written: `on disk 2026-12-04 08:10`. A committed version has
  no time of its own (git keeps none; the commit's date is in the Details
  pane). The line is found by the search of the diff like any other.
- A binary file in a diff (commit, staging, row 0, stash, the changes of
  a branch or an undo entry) is named with its size and date, before and
  after, instead of git's bare "Binary files differ":

  ```text
  Binary file docs/logo.png
    before  48.2 KB    2026-03-01 14:20   (commit a1b2c3d)
    after   51.7 KB    2026-03-03 01:27   (commit 3f2a91c)
  ```

  An added file has only `after`, a deleted one only `before`. git keeps
  no time of a file: for a committed version the date is the commit's;
  for a staged or changed file it is the file's time on disk
  (`(staged)`, `(on disk)`, `(on disk, untracked)`).
- An image (png, jpg, gif, webp, bmp) also gets its pixel size on those
  lines (`800×600`) and, under them, the picture itself: before and
  after side by side, one alone when the file was added or deleted. It
  is drawn with coloured half blocks — two pixels per character, at most
  72 columns wide and 24 rows high — so it is coarse: enough to tell
  which picture it is and that it changed, not to read it. It works in
  every terminal and scrolls with the diff. `image_preview: "off"`
  ("Pictures of image files in a diff" in the Options view) leaves the
  text lines only. Files over 20 MB or 40 megapixels are not drawn.
- In kitty and Ghostty the real picture is drawn instead of the blocks
  (by the terminal itself), when the picture is wholly in view; partly
  scrolled out it is blocks. Nothing to set up: ghh tells the terminal
  from its environment. Not inside tmux.
- Other terminals with graphics — iTerm2, WezTerm, VS Code's terminal,
  foot, Windows Terminal — were not tried yet: `image_preview:
  "terminal"` switches real pictures on there
  (`GHH_IMAGE_PROTOCOL=kitty|iterm2|sixel` names the protocol for one
  ghh does not know). If a terminal leaves something behind, `Ctrl+L`
  redraws the screen, and `"blocks"` is the way back.

## Force-push after a refused push

A push that git refuses because the remote branch has commits yours does
not build on — after a fixup (`m` in staging), a squash, an edit or a
move of commits that were already pushed — is not just an error: ghh
looks at the remote and asks.

```text
┌ Confirm ──────────────────────────────────────────────┐
│  DANGER                                               │
│  origin/feature/coupons has 1 commit                  │
│  your branch does not build on.                       │
│  A force-push removes it from the remote:             │
│    3f2a91c Add coupon codes to checkout (Leela Conrad) │
│  Your 1 commit takes their place.                     │
│  Who pulled them has to repair their branch.          │
│  To keep them instead: No, then F (pull).             │
│  U can put the old one back.                          │
│    Yes     No                                         │
└───────────────────────────────────────────────────────┘
```

- No is preselected; `-y` does not answer it.
- Yes pushes with a lease on the commit the question showed
  (`git push --force-with-lease=<ref>:<that commit>`): when somebody
  pushed again in between, nothing is pushed.
- `U` (or the undo list) forces the old commit back, as long as the
  remote is still where the force-push left it — also a DANGER question.
- Only this kind of refusal is offered a force. A refusal by the server
  (a protected branch), no network, no permission: the error, as before.
- Three settings, group Remote in the Options view (`o`):

| Setting | Default | |
|---|---|---|
| Offer a force-push when a push is refused (`force_push.offer`) | yes | no: the refusal is an error, nothing is asked |
| Force-push: allow on the main branch (`force_push.main`) | no | the main branch is not force-pushed from ghh unless this says yes; the refusal names the setting |
| Force-push: allow for tags (`force_push.tags`) | no | a tag that is on the remote at another commit is not moved unless this says yes |

## Uncommitted changes (row 0)

When the working tree is not clean, the commit list starts with one extra row,
numbered 0, above the newest commit:

```text
0 ● Uncommitted changes: 1 staged, 2 unstaged, 1 untracked
1 ○ a33788b 2026-03-03 01:27 Leela Conrad  [main] Bump version to 1.2.0.dev0
```

- Select it: the Details pane lists the files, each marked staged, unstaged or
  untracked. More files than fit: `Tab` to the Details pane (its border turns
  yellow), then `j`/`k`, `p`/`P` or PgDn/PgUp, `g`/`G` scroll it; the mouse
  wheel over the pane scrolls it too. `Tab` or `Esc` goes back to the list.
- `v` (diff pane): the files in the Files column (click one to see only its
  changes), their changes beside it — staged first, then unstaged, then untracked files as
  additions. An untracked file over 1 MB or a binary one is named, not shown.
- `Enter` on the row opens staging, same as `s`; so does a double click on it.
- In staging: `Enter` (or `c`) writes a message and makes a new commit;
  `m` puts the staged changes **into the last commit** instead — no
  message, that commit keeps its own and gets a new hash (what a commit
  followed by a fixup in `git rebase -i HEAD~2` gives;
  `git commit --amend --no-edit`). The commit keeps its date too: git
  alone would set the committer date to now, ghh keeps it equal to the
  author date. It asks first and names the commit;
  when that commit is already on the remote the question is a DANGER
  one with No preselected, since pushing it then needs a
  [force-push](#force-push-after-a-refused-push). Not into a merge
  commit. `U` undoes it: the commit as it was, the changes staged again.
  On a detached HEAD too: HEAD goes back and stays detached.
- A new commit (`Enter`, `c`) is recorded as well: `U` takes it back and
  leaves its changes staged, while no other commit was made on top. A
  commit that was pushed since stays on the remote, and the question
  says so.
  The setting `commit_mode: "fixup"` ("Enter in staging" in the Options
  view) makes `Enter` do what `m` does; `c` still makes a new commit.
  In a repository without a commit `Enter` makes the first one with
  either setting.
- One hunk of a file is staged alone: `Tab` into the diff marks a hunk
  (`▌` before its lines, `hunk 2 of 3` in the title), `J` / `K` mark the
  next one / the one before, and `Space` stages it, on a staged row takes it
  back. The file is then listed in both groups, as after `git add -p`, and
  the mark goes on to the next hunk: `Space` again takes that one. After the
  last hunk the diff of the next changed file follows; where there is none
  in the group the keys go back to the files. Scrolling takes the mark
  along, so `Space` acts only on a hunk that is on screen. ghh cuts the
  hunk out of git's own diff, byte for byte (line ends, other encodings),
  and only when it is still the one on screen: for a file saved in between
  nothing is staged, the status line says so and the new diff is shown. A
  changed file mode is no part of a hunk. A binary file, a file in conflict
  and a submodule are staged only as a whole, with `Space` in the files.
- Single lines of a hunk: `Shift+↓` in the diff picks its first changed
  line (`Shift+↑` the last one), pressed again it makes the pick longer or
  shorter, and `Space` stages only those lines, on a staged row takes them
  back. While lines are picked the mark is before them alone, the title
  counts them (`hunk 2 of 3 · 2 lines`), `↓` / `↑` (`j` / `k`) go to another
  changed line, also in the next hunk, and `Esc` gives the whole hunk back.
  After `Space` the next changed line is picked. To stage a changed line as
  a change pick its `-` and its `+` line: only the `+` adds the new one
  beside the old. Where the old last line has no line end, a choice that
  would put lines after it is refused and says which lines to take together;
  so is a choice in a hunk that has lines which are not UTF-8 (the pane
  leaves them out).
- A new file is one hunk: `Space` in its diff stages the file, and with
  picked lines only those. The index then has a new file of just these
  lines, and the rest is listed as a change of it, not staged. A symbolic
  link goes only as a whole.
- With the mouse: a click in the diff marks the hunk under it. `.` or a
  right click there opens a menu that starts with "Stage this hunk" (or
  "Unstage this hunk") and "Discard this hunk…"; while lines are picked the
  two are about these, for a right click when it is on them. A double click
  in the diff takes the word, as in every text.
- In staging `Space`, `a` and `A` never make the screen stand still: git
  works beside ghh. A stage that takes longer than a moment (a file of
  gigabytes, tens of thousands of files) is named on the status line with
  its seconds, `Staging big.bin… 3 s  Esc: stop`, for `a` with the files git
  has taken so far, and the row of the file says `staging…`. Meanwhile the
  list and the diff scroll, the searches work and the other views open.
  What needs the index waits: `Space`, `a`, `A`, a commit (`Enter`, `c`,
  `m`), `W`, and the popups of the other views that end in a change, say
  `Staging big.bin: wait, or Esc to stop.` and do nothing. `Esc` in staging
  stops it: nothing of it is staged, and git leaves no lock behind. `q`
  while it runs asks once (`q again to quit, the file stays unstaged`); the
  second `q` stops it and quits. Staging is done by `git add`, so the
  filters of a shell (git-lfs) apply.
- `a` stages all that is not staged, and never an untracked file without
  asking. With untracked files among them a popup asks what to stage:
  "Stage the 2 changed files" (selected, so `a` `Enter` stages what git
  knows and leaves the new files; as `git add -u`), "Stage everything, 44
  files", or Cancel. The numbers are files, also for a folder that is one
  row of the list, and the folder that holds most of the untracked files
  is named (`41 of the 42 are in build/`). With only untracked files left
  it asks too: "Stage the 42 untracked files". Without untracked files `a`
  stages at once. After the changed files alone the status line says what
  was left: `Staged the changed files. 42 untracked files are not staged.`
  `A` takes all of it back.
- Many new files in one folder do not fill the list: a folder git knows
  no file of is one row, `[?] new/ untracked folder, 5000 files`, the
  folder `git status` prints as one line. `\` in staging (and on row 0 of
  the commit list) switches to every untracked file on its own row, and
  back. A folder that holds a tracked file is not folded; its new
  files are listed alone, the folders in it that have none still fold. The
  choice is the setting `staging_untracked` (`"folders"`, the default, or
  `"files"`), kept for the next start; the Options view has it too.
  - `Enter` on a folder row (or a double click, or "Open folder" of its
    menu) goes into the folder: the list shows only what is in it, files of
    any state and the folders below, named from that folder on, and the
    title says where: `Files in new/sub/ (3)`. `Esc` or `Backspace` (or "Up
    one folder" of the menu) come back one level, with the cursor on the
    folder left; from the top level they leave staging as always. `Esc`
    first stops a staging that runs and drops a search, as everywhere.
  - `Space` on a folder row stages everything in it (a repository of its
    own inside stays out). Its diff pane names the files: the number, then
    up to 500 names.
  - Inside a folder `a` and `A` are for that folder alone: nothing outside
    is staged or unstaged, and the status line says `Staged all in new/.`
    The question of `a` counts the files of that folder.
    A commit (`Enter` on a file, `c`, `m`) takes everything that is staged,
    inside the folder or not, as git does.
  - One file staged inside a folder makes git know a file of it: at the top
    level that folder is then no single row, its other new files are listed
    alone. Inside the folder nothing changes: the staged file stays in
    sight there and `Space` takes it back.
  - Row 0 of the commit list folds the same way, at the top level only: one
    line in Details (`? untracked new/ (5000 files)`), one row in the Files
    column and one section in the diff that names the files instead of
    showing them, so nothing of the folder is read. The counts (`5002
    untracked`) are always files; the line sum of the info pane says what it
    leaves out (`without 5000 files in untracked folders`).
- A folder inside the working tree that is a git repository of its own and
  not a submodule is the last row of staging, `[R] libs/tool/ git repository`.
  It is no change: it makes no row 0 and is not counted, and `a` (stage all)
  leaves it out and says so. Staged as files it would be a pointer nobody who
  clones could follow.
- `Space` on that row makes it a submodule (`git submodule add` on the folder
  as it is: nothing is cloned, the URL is not contacted, the folder is not
  touched). The URL is the one of its remote; with several remotes ghh asks
  which (`origin` first), with none it is typed or pasted. One question shows
  the URL, the commit the submodule will point at and what is written
  (`.gitmodules`, `.git/config`, the index), and warns when the URL is a path
  on this machine, when that commit is on no remote branch, or when the
  folder has changes not committed inside it. Refused, with the reason on the
  status line: no commit inside, `.gitmodules` in conflict, a section or a
  `.git/modules/<name>` left from an older submodule of that path, a merge or
  rebase in progress.
- A folder whose `.git` is a file is not made a submodule: a worktree of
  another repository (`git worktree add`) or a repository made with
  `--separate-git-dir` keeps its commits, branches and index outside the
  folder. The row is listed the same; the diff pane names the repository it
  belongs to, says why and what can be done instead (a line in `.gitignore`,
  `git worktree move` out of this tree), and `Space` says so on the status
  line and adds nothing.
- The submodule is then staged (`[A] libs/tool submodule, staged`) with
  `.gitmodules`. `Space` on it takes it back, after a question: it leaves the
  index, its section leaves `.gitmodules` and `.git/config`, and the folder is
  a nested repository again. Only that one section is written and removed:
  other submodules and lines of your own in `.gitmodules` stay as they are,
  staged or not. `Space` on the staged `.gitmodules` alone is refused while
  such a submodule is staged; `A` (unstage all) asks once and takes the
  submodules back with the rest. A submodule added with `git` in a shell and
  not committed yet is taken back the same way.
- In staging: `W` stashes the staged and the not staged changes, as
  `git stash` does: a new file goes along only when it is staged, the
  other new files stay. A popup asks for a name; left
  empty the stash is named `ghh: stash of <branch>`. `Cancel` or `Esc`
  stashes nothing. The popup has more answers, each only when it has
  something to take:
  - "Stash all changes and new files" (`git stash push -u`): the new
    files that are not staged go along too; ignored files never do.
    With only new files in the working tree it is the first answer.
  - "Stash staged changes only" (`git stash push --staged`, git 2.35 or
    later): what is not staged and new files stay where they are.
  - "Stash only `<path>`": the file under the cursor alone, or the
    folder of new files there. A file with staged and not staged
    changes goes whole (the popup says so); what else is staged stays
    staged. The menu of the file (`.` or a right click) has it as
    "Stash this file…" and opens the popup on this answer. For several
    files: stage them, then "Stash staged changes only".

  The first answer is preselected. `W` in the commit list and in the
  stashes view opens the same popup, without the answer for one file.
  When git refuses (a git older than 2.35;
  a file with staged and unstaged changes in the same lines) a popup
  says why and shows what git said, and nothing is changed: no stash is made, the
  changes stay as they were. Staging stays open and says what was stashed; `S`
  shows the stash, `p` there puts it back, and so does `U` (staged again
  for a stash of the staged changes). Refused while a merge or a
  rebase is in progress. The key is also the last entry of the line
  under the panes: `… │ Enter: commit │ m: fixup │ W: stash`.
- In staging: `x` discards the changes of the file under the cursor that
  are not staged: the file goes back to what is staged, or to the last
  commit when nothing of it is staged (`git restore --worktree`); a
  deleted file is back. `X` does it for every file, inside a folder for
  the files in it. What is staged and new files are never touched. Both
  ask first, in a DANGER popup with No preselected, and name the file or
  how many files. A row that has nothing to discard says why and asks
  nothing: a staged row (`Space` unstages it first), a new file (git has
  no copy of it, so `x` does not delete it; `d` does), a file in conflict. Refused
  while a merge or a rebase is in progress. `U` brings the changes back,
  not staged: ghh keeps a snapshot of the uncommitted changes
  (`git stash create`, no entry in the stash list) with the undo entry.
  The undo is refused while a discarded file has unstaged changes again,
  which it would overwrite. In the menu of a file (`.` or a right
  click): "Discard changes".
- With the keys in the diff `x` discards only the marked hunk, or the
  picked lines: the file has there what is staged, or the last commit, and
  the rest of it stays as it is, byte for byte. The question (DANGER, No
  preselected) shows the lines that are lost. Not on a staged row, and not
  when the file was saved since its diff was read. `U` writes the file back
  as it was, not staged; the Undo view shows just that part. Other hunks may
  be staged in between, but once the file itself was changed the undo is
  refused, because it would overwrite that. The whole file is discarded with
  `x` in the files. Of a new file nothing can be discarded, git has no copy
  of it: `d` in the files deletes it.
- In staging: `d` deletes the untracked file under the cursor, or the
  whole untracked folder when the row is one. `D` deletes every untracked
  file, inside a folder those below it. Files git knows are never
  touched (a row of one says so and asks nothing), and ignored files
  stay; a folder that holds one stays with it. Both ask first, in a
  DANGER popup with No preselected, and name the file or how many
  files. Refused while a merge or a rebase is in progress. The delete
  runs beside the UI (git reads every file it keeps: seconds for tens of
  megabytes): the status row says
  `Deleting new folder build/… 2140 files, 2 s  Esc: stop`, counting the
  files as git reads them; the lists and diffs stay free, and what
  changes the index or the files waits for it. `Esc` stops it while the
  files are read: nothing is deleted then. Once they are being removed
  (a moment, at the end) it runs to its end, and so does a delete that
  is not kept for the undo. `q` pressed twice stops it the same way, or
  waits for the removal, and quits. A ghh that is killed while the files
  are removed leaves some of them: the next time staging opens, ghh
  finishes that delete, puts it into the undo list, and says so. `U`
  writes the files again, file by file, so nothing else in a folder is
  touched: ghh keeps them in a commit inside `.git` with the undo entry
  (shaped like a stash, made with `git add` into an index of its own;
  your index and the stash list are not touched). The undo runs beside
  the UI as well (`Restoring new folder build/… 4 s`; it is not stopped,
  and its line stays in the undo list until the files are back). The
  undo is refused while one of the files exists again,
  which it would overwrite. The price: the space on the disk is not
  freed by the delete. It is free when the undo entry is gone (dropped
  from the undo list, or forgotten there with `x` / `X`) and git has
  collected what nothing uses, which it does on its own after about two
  weeks; `git gc --prune=now` does it at once, for every unreachable
  object of the repository. For a delete of more than
  `delete_untracked_big_mb` megabytes (default 50) the question says how
  much stays in `.git`; with `delete_untracked_big: "no_undo"` such a
  delete is not kept (`git clean -fd`): the space is free at once and
  the question says that it cannot be undone. In the menu of an
  untracked row (`.` or a right click): "Delete".
- It is not a commit: edit, squash, move, `m`, `B` and `T` do nothing on it, and
  search does not match it. `\` there does not open a merge: it folds the
  untracked folders of the row, or lists every file again (see above).
- Shown in the top-level list only, not inside a drill view or a filtered list.
- It follows the working tree by itself: a file edited, staged or created in
  another terminal or an editor shows within a few seconds, see
  [Changes made outside ghh](#changes-made-outside-ghh-r).

## Changes made outside ghh (`r`)

While the commit list or the staging screen is shown, ghh looks at the
repository every two seconds, in the background; keys and scrolling never wait
for it.

| What changed outside | What ghh does |
|---|---|
| files edited, staged, created, deleted | row 0, its Details and its diff update by themselves |
| a branch or tag moved without HEAD moving (fetch, new tag), or a switch to another branch on the same commit | the labels update by themselves |
| HEAD moved: a commit, a pull, a rebase, a switch to a branch on another commit | the status line says `Repository changed outside ghh. r: reload` (or `Switched to branch X outside ghh. r: reload`) and keeps saying it until you reload; with the setting `watch_reload: true` the list reloads by itself |

- `r` (or `F5`) loads the list again, in the background like at startup; the
  selected commit is selected again when it is still there. It works at any
  time, not only when the notice is shown. The merge view you are inside,
  collapsed merges and the search of every view come back when the load is
  in, as far as their commits are still there; a merge view whose merge is
  gone is left, and the status line says so (`No longer there: the merge
  view.`). The same after another order (`O`), a pull or a branch switch,
  and after an edit, a squash, a move or a commit made in ghh. Moved in the
  list while it loaded: your place is kept instead.
- After an edit, a squash, a move, `D`, `A`, `m` or a commit the list is
  loaded again in the background too. In a very large repository the first
  rows and what was done are there at once and the rest follows; the next
  change of the history waits for it (`History still loading. Wait before
  ...`), everything else works.
- The list is not replaced under you: with a rebase running in another
  terminal HEAD moves many times, and you decide when to look.
- `watch_reload: true` in the settings (Options view: "Reload the list when
  HEAD moved outside") reloads instead of asking — for two ghh on one
  repository, or a terminal beside it. It waits until HEAD stands still for
  two checks and no rebase, merge, cherry-pick, revert or bisect is under
  way; until then, and while a popup, a menu or another view is open, the
  notice is shown as above. The selected commit is selected again, as after
  `r`.
- Staging follows the same way: its file list and the diff of the selected
  file update by themselves. The cursor stays on its file, not on its row; when
  that file is gone (reverted or committed outside) the cursor stays on the row
  and the diff shows the file now there — look before pressing `Space`
  (a double click on a file is `Space` too: it stages or unstages it; on a
  folder row it is `Enter` and goes into the folder). `r`
  there reads the status at once. A moved HEAD is not reported in staging; the
  notice is on the commit list when you go back.
- Staging never waits for the working tree: it opens with the file list of
  the last check and reads again in the background. While that runs the
  status line says `Refreshing…` and counters not read yet show `…`. On a
  large repository this is the difference between a second and nothing.
  `Space` moves the file to its group at once; `a`, `A` and `r` show their
  result when the reading is in. A commit asks the index itself, so a list
  that is a moment old can never commit something else than is staged.
- Nor does it wait for the history: in a very large repository staging
  opens while the commits are still being read, and files, diffs, `Space`
  and the message editor all work. Only the commit itself waits (`Enter`,
  `c`, `m` say `History still loading. Wait before committing.`); a
  message written meanwhile is kept.
- Not checked while another screen is open (stash, squash, move, edit, search,
  the commit message editor); one check runs when you come back.
- `watch_secs` in the settings sets the interval (default 2, at most 60);
  `0` turns the checks off — `r` still works. On a very large working tree a
  check that takes long makes ghh wait longer before the next one (ten times
  the time the check took), see [docs/SETTINGS.md](docs/SETTINGS.md).

## Branches and tags (`b`, `t`)

`b` in the commit list opens the branches, `t` the tags: one screen with
three lists — local branches, remote branches (`2`, and `2` again for
the other one), tags (`3`, see
[Views](#views-1--6)).

```text
┌ [Local 4]  Remote 2 · Local branches · sort: updated ─────────────────────┐┌ feature/search · last 3 commits ───────────┐
│      Name            Updated          Author         Upstream  Merged     ││+ fd073e6 2026-11-26 22:46 Ned  search: tabs │
│  * ● main            2026-11-26 22:46 Arunas         =         main       ││+ 924595a 2026-11-26 22:46 Ned  search: OR…  │
│>     feature/search  2026-11-25 23:29 Ned Flanders   ↑1 ↓0     no +2      ││  1471cb0 2026-11-20 09:10 Arunas root commit│
│  -   release/0.4     2026-11-20 13:46 Arunas         none      yes        ││                                             │
└───────────────────────────────────────────────────────────────────────────┘└─────────────────────────────────────────────┘
```

- Per ref: last update, author, how it stands against what it tracks
  (`↑1 ↓0`: one to push), and whether it is merged into the main branch
  (`yes`, or `no +2`: two commits only there). `*` is the checked-out
  branch, `-` the one before it (the key `-` switches back to it).
- Tags: `In main` says whether the tagged commit is in the main branch,
  `Remote` whether the remote has the tag (`yes`, `no`, `differs`). The
  remote is asked once, in the background, when the tags are shown.
- `/` filters while you type (every word, in name, author or last commit
  subject); `O` sorts by update, name, or recently checked out.
- The main branch is always the first row, in every order. `Space` pins any
  other branch or tag under it, `Space` again unpins it; pinned ones are
  marked `●`. Pins are kept per repository.
- The right pane shows the last commits of the selected ref, also of a
  branch that is not merged and so has no rows in the commit list; `+`
  marks commits that are not in the main branch. `Tab` moves the focus
  there: `j`/`k` select a commit, and the Changes pane under it shows that
  commit's files and its header, stat and diff (`Tab` again: the Files
  column, where a file picked shows only its changes; once more: the diff). `PgUp`/`PgDn`,
  `p`/`P` and `g`/`G` drive the pane that has the focus. `v` hides and shows both panes; below 100 columns they are
  hidden and the list has the whole width.
- Up to 500 commits of the ref are in that pane. `/` with the focus on
  it filters them — every word in the subject or the author, or the
  start of the hash — through the whole history of the ref, not only the
  rows shown; the title says how many match. `Enter` keeps the filter,
  `Esc` clears it.
- `y` copies the name, `r` reads the lists again, `Esc` goes back.

Changing branches:

| Key | Action |
|---|---|
| `Enter` | switch to the branch. A remote branch (`origin/x`) proposes a local branch for it, name filled in; a tag is checked out detached |
| `-` | switch to the branch checked out before (also in the commit list) |
| `B` | new branch at the selected ref |
| `T` | new tag at the selected ref, lightweight or annotated |
| `R` | rename the local branch or the tag |
| `d` | delete the local branch or the local tag |
| `^` | set what the local branch tracks |
| `\|` | mark to compare; on another one: compare the two — see [Compare](#compare-two-commits-or-branches) |
| `M` | merge or rebase: bring the checked-out branch and the selected branch or tag together |
| `Space` | pin the branch or tag to the top of its list, or unpin it |
| `c` | cherry-pick the commit selected in the commits pane into the checked-out branch |
| `.` | the menu of that commit: copy the hash or the subject, cherry-pick, filter the commits |
| `U` | undo the last change (in every view) |
| `u` | the undo list (from every view) |

- Uncommitted changes at a switch: ghh asks first — stash them and switch
  (preselected), take them along, discard them (DANGER, asks again), or
  cancel. A switch git refuses changes nothing; what was stashed for it is
  put back.
- `M` merges the selected branch or tag into the one you are on, or
  rebases yours based on it. One popup asks which, with the likely answer
  on top, and says under the answers what each does and the git command.
  Only the checked-out branch changes; the main branch is never rebased;
  a rebase of pushed commits asks again (DANGER). Uncommitted changes are
  put back, a conflict can wait, `U` undoes it:
  [merge and rebase](docs/BRANCHES-AND-TAGS.md#merge-and-rebase).
- Delete asks with the tip commit shown. When commits exist only on that
  branch it is a DANGER popup with No as the default.
- `U` takes back the last change — a deleted branch is recreated at the
  same commit, a rename reversed, a switch gone back (uncommitted changes
  go along), discarded changes restored — after asking, and refuses with
  the reason when it is no longer safe. The record survives a restart
  (`undo_journal` setting). What is recorded, and the few things that
  have no undo and why:
  [docs/BRANCHES-AND-TAGS.md](docs/BRANCHES-AND-TAGS.md#undo).
- The undo list (`u`) undoes any recorded change, in any order. A
  Changes pane beside it shows the files the selected line is about — the
  changes a switch set aside, what differs between the two branches, or
  the commit of a deleted or created branch or tag (`v` hides it; `Tab`
  goes to its Files column, where a file picked shows only its changes,
  and on to the changes, which `PgUp` / `PgDn` scroll; needs 100 columns).
- From the commit list, `.` on a commit: "New branch here…", "New tag
  here…", "Branches / tags at this commit".
- The lists follow branches and tags changed in another terminal; a branch
  checked out in another worktree is marked `w` and left alone.
- Reset (soft) to a commit: in the commit list, `.` (or right click) on
  the commit to go back to, "Reset branch to here, keep changes staged…".
  The commits above it leave the branch and their changes stay, staged —
  ready to be committed again as one or re-split
  (`git reset --soft <commit>`). ghh looks at your uncommitted changes
  first: staged ones would mix with what the reset stages, so it offers to
  stash them before. Then a DANGER confirm (No is the default) says how
  many commits go, how many of them are already pushed (a force-push will
  be needed) and whether one is a merge. `U` undoes it.
- The same menu has "Pull into the current branch" (key `F`).
- Pull: `F`, from every view, brings the current branch up to date with
  the branch it tracks. It fetches in the background and fast-forwards by
  itself; uncommitted changes are kept (when the pull rewrites a file you
  changed it asks: stash, pull, put back). When both branches have new
  commits it asks once — rebase or merge — with the likely answer on top
  (from git's `pull.rebase`, the `pull_mode` setting, or what your commits
  are) and the reason shown. A conflict stops the pull without losing
  anything: "Resolve them" in its popup opens the files
  ([resolve conflicts](#resolve-conflicts)), or resolve in your editor and
  mark them in staging (`Space`); `F` continues — or aborts back to exactly before. `U` undoes a pull.
- Cherry-pick: `Tab` to the commits of a branch (local, remote) or a
  tag, the cursor on a commit, `c` — or `.` / a right click on the commit,
  "Cherry-pick into the current branch…". From the list of refs `c` and
  `.` are about the commit selected in the pane (the newest at first). ghh asks, naming the commit and
  the branch you are on, then copies the commit onto that branch
  (`git cherry-pick <commit>`). The copy keeps author, message, committer
  and both dates of its source: only parent and hash differ (the setting
  `cherry_pick_committer` can name you as committer instead, as git does).
  Uncommitted changes are stashed first and put back afterwards. A merge commit is not picked; a commit whose
  changes the branch already has makes no empty commit. A conflict stops
  the pick without losing anything: [resolve it](#resolve-conflicts) in ghh
  or in your editor, then `c` — in any view; in staging `Enter` too —
  continues, or cancels back to exactly before. The status line of every
  view says so until then, also after a restart. `U` undoes a pick.
- Revert: in the commit list `R` on a commit — or `.` / a right click,
  "Revert commit…". ghh asks, naming the commit and the branch you are
  on, then makes one new commit on top that takes the changes of that
  commit back (`git revert <commit>`, git's own message `Revert "…"`); no
  history is rewritten. Uncommitted changes are stashed first and put
  back afterwards. When it cannot, the status line says why: a merge
  commit (git cannot tell which side to take back), a detached HEAD, a
  rebase, merge or pull in progress, a commit the branch does not have,
  or changes that are already gone (`Nothing reverted`). A conflict —
  later commits changed the same lines — stops the revert without losing
  anything: [resolve it](#resolve-conflicts) in ghh or in your editor,
  then `c` continues, or cancels back to exactly before, as for a
  cherry-pick. `U` undoes a revert.
- A branch or a tag at any commit: in the commit list `B` (branch) or
  `T` (tag) on the commit asks for the name — the same popups as `B` and
  `T` in the branches and tags views and as "New branch here…" / "New
  tag here…" in the `.` menu. `U` undoes it.
- Push only part of your work: in the commit list `w` on a commit pushes
  the current branch up to that commit; the newer ones stay local
  (`git push origin <commit>:refs/heads/<branch>`). It asks first.
- A branch that tracks a remote branch of another name (`input-probe`
  tracking `origin/main`): `w` asks where to push, with "Push as
  origin/input-probe" preselected; "Push into origin/main" is the second
  answer, red and followed by a DANGER question when that is the main
  branch. The `Upstream` cell of such a branch is yellow.
  [More](docs/BRANCHES-AND-TAGS.md#a-branch-that-tracks-another-name)
- The remote: `f` fetches (with prune; `f` works in every view), `w` pushes the branch or tag
  (asks), `X` deletes it on the remote (DANGER). They run in
  the background; the status line names the one running. Every flow, popup
  and rule:
  [docs/BRANCHES-AND-TAGS.md](docs/BRANCHES-AND-TAGS.md).

## Open in the browser

The menu (`.` or a right click) of a commit, a branch or a tag has a section
for the server of its remote, "on GitHub" for example:

- "Open the commit in the browser", also "the branch" and "the tag".
- "Open pull request #42 in the browser", on a commit in the commit list,
  when its message or that of the merge that brought it in names one.
- "New pull request from it, in the browser", on a branch that is not the
  main one.
- "Copy the web address".

GitHub, GitLab, Bitbucket and Codeberg are known, also behind a host name
of your own in `~/.ssh/config`. For another server say once what it is, in
the [settings](docs/SETTINGS.md#global-settings): `web_hosts`.

- The remote is the one the branch tracks, else `origin`. In a fork that is
  the fork: a pull request of the original is not found there.
- A commit or branch that is not pushed has no page. ghh says so and opens
  nothing. It goes by the last fetch or push.
- Without a browser (over ssh, no desktop) the address is copied, and shown
  on the status line.
- The address is made from the remote without a user name or password in it,
  and handed to `xdg-open` (macOS: `open`, Windows: `rundll32 url.dll,FileProtocolHandler`) without a shell.

## Compare two commits or branches

Which commits only one of two branches has, and what differs between their
files. Branches, tags and commits are compared, also with each other, and
any of them with the uncommitted changes. They are chosen in the menu (`.` or a right click)
of the commit list, of the branches and tags, and of their commits pane,
section "compare":

| Entry | What it does |
|---|---|
| Compare with the branch you are on | on a branch or tag, in one step: what it did since it left the branch you are on |
| Compare with the uncommitted changes | this commit, branch or tag against the files on disk, staged or not. Untracked files are not part of it |
| Mark to compare (`\|`) | keeps this one as the first: `◆` in front of its row, and its name on the status line. The mark stays while you go to another view |
| Compare with the marked one (`\|`) | on the second: compares the two |
| Mark this one instead | the mark goes to this one |
| Unmark (`\|` on the marked one) | nothing is marked any more; so does `Esc` in the commit list, when there is nothing else for it to leave |

`|` is the quick way: on the first it marks, on the second it compares, on
the marked one it takes the mark off. It works in the commit list, in the
branches and tags, and in their commits pane.

While something is marked, the menus of these lists have only what is about
the mark: to compare and to unmark; on the marked one also the comparison
with the branch you are on (a branch or tag) and with the uncommitted
changes. The other actions still have their keys, and their entries are back
once nothing is marked.

```text
┌ [feature/search 2]  main 2 ──────────────┐┌ Files [3] ─────────┐┌ Changes [63% - 1:19 / 30] ───┐
│  a25149d 2026-12-16 23:00 Ann  search: … ││>All files          ││  4   4  let line_4 = 4;      │
│  962c453 2026-12-16 23:00 Ann  search: … ││ M README.md +1 -0  ││  5     -let line_5 = 5;      │
│                                          ││ M parser.rs +1 -1  ││      5 +let line_5 = 55;     │
│                                          ││ A search.rs +1 -0  ││  6   6  let line_6 = 6;      │
└──────────────────────────────────────────┘└────────────────────┘└──────────────────────────────┘
┌ Compare ───────────────────────────────────────────────────────────────────────────────────────┐
│main → feature/search: only what feature/search did since they parted                           │
│3 files  +3 -1 lines                                                                            │
│main            72e4ff1 "fix: wrong limit" (Ann)                                                │
│feature/search  a25149d "search: describe it" (Ann)                                             │
│Parted at       43b4dd8 "add parser" (Ann)                                                      │
└────────────────────────────────────────────────────────────────────────────────────────────────┘
```

On the left the commits only one side has. The title names both sides with
their number of such commits, the one shown in brackets. On the right the
files and the changes of the whole comparison, from the first side to the
second.

The comparison lies over the view it was opened from and stays there until
`Esc` or `Backspace`, as a merge view does. Go to another view and come
back, and it is as it was left: side, commit, filter, scroll position. What
jumps to a commit of the list ("Show in the commit list", the origin of a
line, a commit just made) shows the list itself; `1` brings the comparison
back. There is one at a time: a new one takes its place. It is not kept when
ghh is quit.

There are two ways to compare, and the menu of the view switches between them:

- **Only what it did since they parted** (`git diff a...b`): the second side
  against the last commit both have. What the first side got meanwhile is
  not in it. Used when one of the two is a branch or a tag.
- **All that differs, as they are now** (`git diff a..b`): the files of one
  against the files of the other. Used for two commits, from the older to
  the newer one, and with the uncommitted changes.

| Key | What it does |
|---|---|
| `Enter`, double click | on a commit: the changes of this commit only, then of the one the cursor goes to. Again: of the whole comparison |
| `←` / `→` | between the two sides, from every pane; a click on the name in the title too. Each side keeps its cursor |
| `I` | swap the two sides: what was added is then removed |
| `.`, right click | the menu: copy the hash, the keys here, the other way to compare |
| `/` | filter the commits; in the files and the changes the search of every diff |
| `Tab` | commits / files / changes |
| `y` | copy the hash of the commit |
| `r` | read again: a branch that moved is compared where it is now |
| `Esc` | to the commits, their filter off, the whole comparison, then back to the view under it |

Everything is read beside the UI. Between two far apart releases the
changes can be gigabytes: the first 8 MB of them are shown, and the bottom
pane says so; its number of files and lines is always of all of it. On the
Linux kernel the changes from 7.0 to today are on screen in under a second,
those since 2.6.12 in three. Leaving the view ends git. Nothing in this view
changes the repository.

## Resolve conflicts

A merge, rebase, cherry-pick, revert or stash that stops on a conflict
leaves files marked `[U]` at the top of staging (`4`). `Enter` (or a double
click) on one opens it; the popup of an operation ghh started offers the
same as "Resolve them", for the first file.

```text
 CONFLICT  ←→: side  j/k: next  Space: take  Enter: edit  U: undo  Esc: back  .: menu  h: help
┌ ours: main [taken] ─────────────────┐┌ theirs: feature ────────────────────┐
│  3   fn main() {                    ││  3   fn main() {                    │
│  4 │+    let port = 8080;           ││  4 │     let port = env_port();     │
│  5   }                              ││  5   }                              │
└─────────────────────────────────────┘└─────────────────────────────────────┘
┌ result: server.rs  conflict 1: from ours ─────────────────── 100% - 1:3 / 3 ┐
│  3   fn main() {                                                            │
│  4 │+    let port = 8080;                                                   │
│  5   }                                                                      │
└─────────────────────────────────────────────────────────────────────────────┘
 Took ours for conflict 1
```

Ours is on the left, theirs on the right, the file as it will be below. On a
terminal under 120 columns all of it is in one pane, the sides under each
other, with the same keys.

| Key | What it does |
|---|---|
| `←` / `→` | the side the next `Space` is about (also `Tab`) |
| `Space` | take that side, or leave it out again. Both can be taken: they stand in the order you took them |
| `Enter` | edit the result of this conflict as text. Nothing taken yet: it starts with both sides. Saved empty, neither side stays |
| `j` / `k` | next / previous conflict; `g` / `G` the first / last; `PgUp` / `PgDn` scroll, all panes together |
| `U` | take back the last change made here, one by one (it is not in the undo list) |
| `.` | what each side changed, the result against a side, the commits behind a side; open the file in `$EDITOR`; take the whole file from one side, start over (these two ask first) |
| `Esc` | back to staging. With no conflict left it asks "Mark it resolved?", then opens the next file; after the last one the question that continues the operation |

- Every choice is written to the file at once; a conflict without one keeps
  git's markers. So you can leave at any moment and go on later, or in your
  editor.
- A file that something else changed meanwhile is read again, never written
  over. Choices made before that are plain text of the file then.
- In a rebase git's "ours" is the branch your commits are put on, and "theirs"
  your own commit. The titles name both sides, so you need not remember it.
- The text editor holds one conflict, without syntax colours. In it `Tab` is a
  tab; `Shift+Tab` goes to Save / Cancel. Line ends (also of Windows) stay as
  they are. Text that is not UTF-8 can be taken, but edited only in `$EDITOR`.
- A file one side deleted, or one that is not text, has no lines to choose
  in: a popup asks which of the two stays. A submodule is not resolved here.
- `Space` on a `[U]` row in staging marks it resolved without opening it; it
  asks first (No is selected) while the file still has markers.

## Message editor

One editor for the commit message (staging), the message in Edit Commit and
the squash message. The first two open ready to type (`[INSERT]` in the
title). The squash message opens in view mode (`[VIEW ONLY]`): the combined
message is ready, `Enter` saves it, `i` edits it. The line above the buttons
names the keys.

| Key | Edit mode `[INSERT]` | View mode `[VIEW ONLY]` |
|---|---|---|
| `Enter` | new line | execute the selected button |
| `Ctrl+Shift+Enter`, `Ctrl+S` | execute the selected button | `Ctrl+S` does |
| `Tab`, `Shift+Tab` | switch `[ SAVE ]` / `[ CANCEL ]` | same |
| `Esc` | drops a selection; else to view mode | drops a selection; else cancel, asks first when the text changed |
| `Ctrl+V`, paste | insert, line breaks kept | same, switches to edit mode |
| `i` `a` `A` `o` `O` `x` `h` `j` `k` `l` `0` `$` | typed as text | vim keys |
| `Shift` + `←` `→` `↑` `↓` `Home` `End` | select from the cursor (`Ctrl+Shift` + `←` `→`: by word) | same |
| `v` | typed as text | start a selection on the cursor's character; the moves grow it, `v` or `Esc` drops it |
| `Ctrl+A` | select the whole text | same |
| `Ctrl+C` | copy the selection to the clipboard; nothing selected: the whole text | same (`y` copies the selection and ends it) |
| `Ctrl+X` | cut the selection to the clipboard | `d`, `x` or `Delete` on a selection |
| typing, `Ctrl+V`, `Backspace`, `Delete` on a selection | replace it / take it out | — |
| `Ctrl+Z` | undo the last edit | same, `u` too |
| `Ctrl+Shift+Z`, `Ctrl+Y` | redo what was undone | same, `Ctrl+R` too |
| `cc`, `dd` | typed as text | cut the line: it is removed and kept for `p`, and copied to the clipboard |
| `yy` | typed as text | copy the line, to the clipboard too |
| `p` / `P` | typed as text | paste the kept line below / above the cursor's line |
| `Alt+↓` / `Alt+↑` (`Alt+j` / `Alt+k`) | — | move the line down / up, the cursor with it |
| `F1` | help: every key of the editor | same |
| `?` | typed as text | help |

- Save does not rewrite anything yet: commit, edit and squash each ask in
  their confirm popup afterwards. Edit and squash rewrite history: their
  question is a DANGER one and opens with No preselected (`y`, or `←` and
  `Enter`, answers yes).
- The line above the buttons names the keys used most; `?` in view mode
  (`F1` in either mode) opens the full list. It closes with `?`, `F1`,
  `Esc` or `Enter` and leaves the text, the cursor and the mode as they were.
- `cc` here cuts and stays in view mode (vim's `cc` would start typing);
  the kept line lives as long as the editor is open, so `p` works without
  a clipboard; `Ctrl+V` pastes the system clipboard. Where the terminal keeps `Alt+↑`/`Alt+↓`
  for itself, `Alt+j`/`Alt+k` move the line.
- Undo goes back one edit at a time: a word typed without a stop, a
  paste, a cut line, an earlier message taken with `Alt+p` or `Tab`. It
  reaches back to the text the editor opened with and is forgotten when
  the editor closes. Most terminals send `Ctrl+Shift+Z` as `Ctrl+Z`:
  there `Ctrl+Y` redoes.
- Selected text is drawn as a selection in a pane is, and the row above
  the keys says how much it is (`2 lines, 22 characters selected`); the
  keys named under it are those of the selection then. `Ctrl+C` leaves it
  selected and the status line says `Copied 8 characters to clipboard.`
  It never quits ghh in the editor: `Esc` leaves. A selection goes on
  outside the rows shown; what is copied is the text.
- A terminal that keeps `Shift` with the arrows for itself: `Esc`, then
  `v` in view mode, or the mouse.
- Mouse: a click on a button executes it; a click outside the popup is
  `Esc`; the wheel moves the cursor a line. In the text a click puts the
  cursor there, a drag selects, `Shift` with a click selects up to there;
  a second click on the same place selects the word, a third the line, a
  fourth all of it. A right click opens a menu: "Copy selection" while
  text is selected (it stays selected), "Copy whole text", "Paste from
  clipboard". The numbers before the entries pick them, as in every menu.
- `Ctrl+Shift+Enter` needs a terminal that tells it from `Enter`: one with the
  kitty keyboard protocol (kitty, Ghostty, foot, Alacritty, for example;
  WezTerm when enabled in its settings). ghh turns the protocol on when the
  terminal reports it. In a terminal without it (macOS Terminal.app, GNOME
  Terminal, tmux without `extended-keys`) `Ctrl+Shift+Enter` arrives as `Enter`
  and adds a line: use `Ctrl+S`, or `Esc` and then `Enter`.

## Selecting text in a one-line input

The name of a choice popup (new branch, new tag, rename, add repository),
the text fields of the search popup, the author and date of the Edit popup
and a value typed in Options:

| Key | Does |
|---|---|
| `Shift` + `←` `→` `Home` `End` | select from the cursor (`Ctrl+Shift` + `←` `→`: by word) |
| `Ctrl+C` | copy the selection to the clipboard. Nothing selected: what the key did before (in a choice popup and in Options it quits ghh) |
| `Ctrl+X` | cut the selection (a name popup that shows an earlier name: forgets that name, as before) |
| typing, `Ctrl+V` | replace the selection |
| `Backspace`, `Delete` | remove the selection |
| a move without `Shift`, `Tab`, `↑` / `↓` | drop the selection |

Mouse, in a choice popup and in the search popup: a click puts the cursor
there, a drag selects, `Shift` with a click selects up to there, a double
click selects the whole text. A right click opens a menu, also in the Edit
popup: "Copy selection" while text is selected, and "Paste from clipboard".
The dates of the search popup are typed
through a mask and have no selection. The filters and the find / go bars
have none either: a few letters, typed to be thrown away.

## Earlier messages and names (`↑` / `↓`, `Alt+p` / `Alt+n`)

ghh remembers what you type as commit messages, branch names and tag
names, per repository, and offers it again.

| Where | Key | Does |
|---|---|---|
| a popup that asks for a branch or tag name (new, rename) | `↑` / `↓` | the name you typed before that, newest first; `↓` past the newest: what you were typing |
| | typing, then `↑` / `↓` | only the names that have every word typed; those that start with it first |
| | `Tab` | completes what is typed to the first name shown that starts with it (the shortest); nothing to complete: the next option of the popup |
| | a click on a suggestion | that name into the input. A click on `...`: the next suggestions; on `...` before them: the ones before. The options take no click |
| | `Ctrl+X` | forgets the name that is shown |
| | `Esc` | first your own text back, then closes |
| | `Ctrl+↑` / `Ctrl+↓`, `Tab` | the popup's options (create and switch / create only / …): the plain arrows walk the names now |
| a message editor (commit, edit, squash) | `Alt+p` / `Alt+n` | the older / newer message, whole; with text typed, only messages that have the words of the cursor's line; the title says `history 2 / 14` |
| | `↑` / `↓` | the same, starting from an empty message and for as long as they are the only keys pressed (like a shell's history). Any other key — a letter, `→`, `End` — keeps the message that is shown; from then on the arrows move the cursor in it, as in every message you are writing |
| | `Tab` in edit mode, cursor at the end of the first line | completes to an earlier message whose subject starts with what is typed: the whole message, subject and body (the suggestions row says `(+3 lines)` for one that brings a body). A body you already wrote stays — then only the subject is completed. `Tab` again: the next one, around. Nothing starts with it: `Tab` switches Save / Cancel, as always |
| | a click on a suggestion | as `Tab` on that one. A click on `...`: the next suggestions; on `...` before them: the ones before |

- Suggestions stand from the shortest match to the longest: what starts
  with the typed text first (`abc`: `abcd`, `abcdef`, `abcd and more`),
  then what only has it (`x-abc`); of equal length, the newer one first.
  So in the search popup and the add popup of Repositories. The walk
  with `↑` / `↓` stays newest first.
- A suggestion longer than 40 characters is shown cut, with `...`
  (`suggestion_width`, 10–200); completing it brings the whole text.
- The row under an input says what there is, as the search popup does:
  `Suggestions: fix/rounding   feature/coupons   ...`, the letters you
  typed picked out.
- An entry is kept when the commit, the branch or the tag was made — not
  when the popup was cancelled or refused the name.
- Kept in `.git/ghh/inputs.json`: at most 1000 entries per repository,
  messages and names together (`input_history_keep`); over that, the one
  used longest ago goes. `input_history: false` switches it off.
- `complete_from_repo: true` (off by default; "Also offer what the
  repository has" in the Options view) adds, after your own entries, the
  subjects of the repository's commits, its branch names and its tag
  names. A name that exists is refused by the popup as before: it is
  there to build on (`release/1.1` → `release/1.2`).

## Browse stashes (`S`)

Press `S` in the commit list. Same shape as the main screen: stash list on the left,
right of it the files of the selected stash and its full patch (untracked files
from `stash -u` included; pick a file to see only its changes, as in the
[Files column](#changed-files-beside-the-diff) of the commit list), details at the bottom (ref, hash, base commit, date, author, message,
per-file stat).

| Key | Action |
|---|---|
| `j`/`k`, `g`/`G` | select stash — or pick a file, or scroll the changes, when that pane has focus |
| `Tab`, `Shift+Tab` | switch focus: list / files / changes |
| `PgUp`/`PgDn` | page the pane that has the focus |
| `a` | apply to the working tree, stash kept. `U` takes its changes out of the files again (refused once one of them was changed since) |
| `p` | pop: apply, then remove (asks first; kept if it conflicts). `U` puts the stash back into the list; the files keep what the pop wrote |
| `d` | drop without applying (DANGER confirm, default No) |
| `r` | reload list |
| `W` | a new stash of the uncommitted changes: asks for a name and what to take; the new stash is the first of the list |
| `Esc`, `Backspace` | back |

`W` makes a stash in staging and in the commit list too
(see [Uncommitted changes](#uncommitted-changes-row-0)).

Mouse: click selects / focuses, a double click on a stash asks to pop it
(as `p`), wheel scrolls the pane under the cursor. Text is selected by dragging over it (a double click on text: the word); `Ctrl+C` copies it, a key or the wheel drops it.

`y` copies the name of the stash (`stash@{n}`). `.` on the list, or a
right click on a stash (which selects it), opens its menu: copy the name,
copy the details, copy the diff, apply, pop, stash the uncommitted changes, and under a
line "Drop this stash". Every entry is the key written beside it, so pop
and drop ask as the keys do. A right click on the Details pane: "Copy
details", the whole text of the pane. Pop and drop
verify the `stash@{n}` still points at the listed stash before acting, so a stash
added from another terminal can't make them hit the wrong one.

## Reflog (`6`)

Git notes every move of HEAD and of each branch: a commit, an amend, a
checkout, a reset, every step of a rebase, a pull. That is the reflog, and
it is the way back to a commit no branch has any more — as long as git keeps
the entry (about 30 days for such a commit, 90 for the others). The undo list
(`u`) knows what ghh did; the reflog knows what was done anywhere: a shell,
an IDE, another ghh.

```text
┌ Reflog: HEAD (8)  3 only here ─────────────────────────────┐┌ Files [1] ───┐┌ Changes ─────────────────┐
│>   0 2026-12-07 21:54 reset            moving to HEAD~1  c2││>M f +1 -1    ││  commit 7cf7c34  T  …     │
│  * 1 2026-12-07 21:54 commit (amend)   c3 amended          ││              ││  c2                       │
│    2 2026-12-07 21:54 checkout         moving from topic t…││              ││  @@ -1 +1 @@              │
│  * 3 2026-12-07 21:54 commit           topic work          ││              ││ -1                        │
└────────────────────────────────────────────────────────────┘└──────────────┘└───────────────────────────┘
┌ Details · changes: the entry's commit (d) ───────────────────────────────────────────────────────────────┐
│HEAD@{1}   date: 2026-12-07 21:54   by: T                                                                 │
│did   commit (amend): c3 amended                                                                          │
│now   a559e6c  c3 amended   only this reflog keeps it: n makes a branch here                              │
│was   604a309                                                                                             │
└──────────────────────────────────────────────────────────────────────────────────────────────────────────┘
```

Newest first: the number of the entry (`HEAD@{1}`), when, what moved the
ref, git's text and the subject of the commit the ref was put on. Beside the
list the files and the changes of that commit, as in the Stashes view; at
the bottom who did it, the commit now and the commit before.

- `*` (and yellow text): no branch, tag or stash has the commit of that
  entry — only the reflog keeps it. `O` shows only those entries. The marks
  come a moment after the list on a big repository (the title says
  "looking for lost commits…").
- The newest 1000 entries are read.

| Key | Action |
|---|---|
| `j`/`k`, `g`/`G`, `PgUp`/`PgDn` (`P`/`p`) | select an entry — or pick a file, or scroll the changes, when that pane has the focus |
| `Enter`, `Tab`, `Shift+Tab` | `Enter`: into the files, then the changes; `Tab`: the next pane |
| `O` | only the entries whose commit is on no branch, tag or stash / all |
| `d` | changes pane: what the *entry* changed (the commit before against its own — an amend, a whole rebase, a pull, a reset as one diff) / the changes of its commit |
| `v` | hide / show the files and changes beside the list (`side_panes.reflog`); remembered, also after a restart. Hidden, they are not read; `d` shows them again |
| `N` | the reflog of the next ref: HEAD, the checked-out branch, the branch last selected in the local branches, the stash |
| `/` | filter the entries: words of the kind, the text, the subject, the date or the hash. In the files and the changes it is their own search, as everywhere |
| `B` / `T` | new branch / new tag at the commit of the entry |
| `c` | cherry-pick that commit into the checked-out branch (asks first) |
| `y` | copy the full hash |
| `.`, right click | the menu: the above, and the entries below |
| `r` | read the reflog again |
| `Esc`, `Backspace` | back a step: to the list, filter off, all entries, then to the commit list |

Only in the menu:

- **Make the branch left here again…** — on a `checkout: moving from topic
  to main` entry whose `topic` was deleted since: the "New branch" popup
  with that name, at the commit the branch was on when it was left. (git
  deletes a branch's own reflog with the branch; HEAD's still has this.)
- **Switch to this commit (detached)…** — asks, as a switch to a tag does.
- **Show in the commit list** — leaves the view with the cursor on the
  commit, when the list has it (it has not when the commit is on no branch).
- **Copy the entry's name** — `HEAD@{3}`.
- **Put the current branch back to this entry…** — moves the checked-out
  branch to the commit of the entry (`git reset --keep`). A DANGER question
  with No preselected says how many commits leave the branch and how many
  come back. Uncommitted changes stay; git refuses, changing nothing, when
  one of them is in a file the move rewrites. `U` moves the branch back.
  Not offered on a detached HEAD; refused during an unfinished pull,
  cherry-pick or rebase.

A new branch, a tag and a put-back are undo entries like any other. The view
is read again after each action; a change made outside ghh needs `r`.

Mouse: a click selects, a double click on an entry is `Enter`, the wheel
moves or scrolls the pane under it, a border between two panes can be
dragged (`splits.reflog`). A right click on the Details pane: "Copy
details". Text is selected by dragging over it (a double click on text: the word); `Ctrl+C` copies it, a key or the wheel drops it.

## Options (`o`)

`o` lists every setting of ghh, in groups (Session, Remote,
Commit and input, Undo, Loading, Looks, Layout, Diagnostics), each with
its value:

```text
┌ Options: 32 settings listed ───────────────────┐┌ About this setting ───────────────┐
│▾ Session                                       ││Pull: both sides have new commits  │
│  Start where you left                   yes    ││pull_mode                          │
│  Ask before quitting                    no     ││                                   │
│▾ Remote                                        ││Pull (F) when your branch and …    │
│> Pull: both sides have new commits      ask    ││                                   │
│  Tags: ask the remote which it has      yes    ││Value    ask                       │
│▾ Commit and input                              ││Takes    ask | rebase | merge      │
│▾ Undo                                          ││Default  ask                       │
│▾ Loading                                       ││From     the built-in default      │
│▾ Looks                                         ││Applies  at once                   │
│▸ Layout  22 more: Enter opens                  ││                                   │
│▾ Diagnostics                                   ││                                   │
└────────────────────────────────────────────────┘│                                   │
┌ Actions ───────────────────────────────────────┐│                                   │
│                                                ││                                   │
│  [ RESTORE DEFAULT SETTINGS ]                  ││                                   │
│                                                ││                                   │
└────────────────────────────────────────────────┘└───────────────────────────────────┘
```

| Key | Does |
|---|---|
| `j` / `k`, `PgUp` / `PgDn` (`P` / `p`), `g` / `G` | move in the list |
| `Space`, `Enter`, a double click on the line | change: yes / no flips, one of several goes to the next, a number goes one up; on a group heading: fold / unfold |
| `Enter` on a number or a text | type the value in its row (`Enter` sets, `Esc` leaves it); a number is kept inside its range |
| `+` / `-` | next / previous value, a number one up / down (`-` is not "previous branch" in this view) |
| `d` | back to the default; on the Layout heading: every size and pane |
| `R`; or the button `Restore default settings` in the pane under the list: `Tab` (or `j` past the last line) and `Enter`, or a click | every setting of this repository back to its default. Asks first (No preselected) and lists what will change; settings locked by `overrides` and other repositories are not touched |
| `/` | filter by words of the name, the key or the text; finds settings in folded groups too. `Esc` clears |
| `v` | hide / show the pane beside the list |
| `y` | copy the description: the whole text of the pane beside the list (name, key, what it means, value, default, where the value comes from) |
| `.`, right click | the menu: "Copy selection" while text is selected, "Copy description". A right click on a line selects it first |
| drag with the mouse; double click outside the lines of the list | select text (a double click: the word, again: more); `Ctrl+C` copies it, `Esc` drops it |
| `r` | read the settings files again now |
| `Esc` | back to the commit list |

- A change is used at once and written at once, into the settings file
  of this repository (`~/.config/ghh/repos/<name>-<hash>.json`; and into
  `.ghh-settings.json` of the repository when that file exists). Other
  repositories keep their values. A repository that is moved to another
  folder keeps its settings
  ([how](docs/SETTINGS.md#moved-and-deleted-repositories)).
  Four settings are used from the next start only (the session, where the
  undo list is kept, the log file); the pane beside the list says so.
- A value that is not the default is drawn bright. The pane beside the
  list says what the setting means, what it takes, its default, and
  where the value comes from: the built-in default, `defaults` of the
  settings file, this repository's settings file, the file inside the
  repository, or `overrides`.
- A setting forced by `overrides` is shown as `locked` and is not
  changed: `overrides` wins over everything, so it is changed in that file.
- The group Layout (the sizes of the panes of every view, the panes
  shown with `v`) is folded at first: those are set by dragging a border
  and by `v`. They can be read and set there by number, and `d` on the
  heading puts them all back.
- The last group, More Information, is for reading: the settings files,
  the repository and its origin, and ghh itself — version, build hash and
  date, author, license, where the source is.
- **Several ghh, or an editor.** ghh looks at the settings files every
  two seconds. When another ghh or an editor changed one, each setting
  with a new value is used here too, and the status line names them
  (`Settings reloaded: pull_mode, confirm_quit`). A size or a pane you
  changed in this window yourself stays as you set it. A file that cannot
  be read (saved half-way, a typing mistake) changes nothing and is named
  once. On quit ghh writes only what was changed in it, so one ghh never
  puts its old values back over what another one set.

Every key of the settings files: [docs/SETTINGS.md](docs/SETTINGS.md).

## Another repository (`i`)

`i` lists the repositories ghh was used in, the one opened
last on top, and opens another one without leaving ghh:

```text
│ ghh │ 1 List  2 Branches  3 Tags  4 Staging  5 Stashes  6 Reflog  i Repos  u Undo  o Options  │  h/?: help  Enter: open  a: add  …›
┌ Repositories (3) ──────────────────────────────────────────────┐┌ develop · last 30 commits ──────────────┐
│ !* tools-ghh   main      just now   ~/dev/tools-ghh            ││  a1b2c3d 2026-12-05 18:40 You  fix the… │
│> !  sample-repo develop   3 h ago    ~/dev/sample-repo         ││  9f8e7d6 2026-12-04 11:02 You  add the… │
│     scratch-a   missing   12 d ago   /tmp/scratch-a            │└─────────────────────────────────────────┘
│                                                                │┌ Files [2] ────┐┌ Changes ───────────────┐
│                                                                ││>M src/a.rs +3 ││ commit a1b2c3d  You  … │
│                                                                ││ M src/b.rs +1 ││ diff --git a/src/a.rs… │
└────────────────────────────────────────────────────────────────┘└───────────────┘└────────────────────────┘
┌ Details · sample-repo ────────────────────────────────────────────────────────────────────────────────────┐
│Path           /home/you/dev/sample-repo                                                                   │
│On             develop                                                                                     │
│Origin         git@github.com:you/sample-repo.git                                                          │
│Shells         1 open                                                                                      │
│Last accessed  2026-12-05 19:02 (3 h ago)                                                                  │
└───────────────────────────────────────────────────────────────────────────────────────────────────────────┘
```

| Key | Does |
|---|---|
| `j` / `k`, `g` / `G`, `PgUp` / `PgDn` | move; the wheel too, a click selects |
| `/` | filter by words of the name or the path; `Esc` clears it |
| `Enter`, double click | open the repository under the cursor |
| `A` | add a repository by its path, `Tab` completes it: "Add and open" or "Add only" |
| `x` | take the row off the list (asks first) |
| `r` | read the list again |
| `Tab` / `Shift+Tab` | the keys go to the next / previous pane: list, commits, files, changes |
| `v` | hide / show the panes beside the list (`side_panes.repos`) |
| `y` | copy the name of the repository |
| `.`, right button | menu of the pane: see below |
| `Esc`, `Backspace` | the keys back to the list, then the filter off, then back to the commit list |

- `Enter` closes the repository that is open as `q` closes it — its
  settings, its session and its undo list are saved — and starts the
  other one as `ghh <path>` starts it: with its own settings, where you
  left it ([Start where you left](#start-where-you-left)). The terminal
  stays as it is. Coming back, the first repository opens where it was
  left: in this list.
- A shell of `!` stays with its repository ([Shell](#shell-)): it
  lives on while another repository is open and is there again after
  coming back. `!` before the name marks the repositories that have
  one, `*` the open one; the Details pane says how many
  (`Shells 1 open`).
- `a` asks for the path of a repository; any folder inside it will do.
  `~` is the home folder, a path that is not absolute starts at the
  repository that is open (`~user` and `$VAR` are not expanded). The
  input starts with the folder the open repository is in. Under it
  stand the folders the path could go on with, git repositories among
  them in green, and `Tab` completes as a shell does: to the one folder
  that matches, with `/`, or as far as all that match share; with
  nothing to complete it moves to the answers, as `↓` does. A click on a
  folder puts it into the path. Names match
  as typed, and without regard to case when nothing does; folders that
  start with `.` are offered after a `.`. The same row says what is at
  the path while it is typed: `Repository: <root>` (green; the root is
  what is listed), `Not a git repository` (gray: a folder with nothing
  below it to offer), `No such folder` (red). `Enter` checks again and
  keeps the popup open with the reason when the path cannot be added.
- The last column is the path, the home folder as `~`, cut where the
  list ends; a list too narrow for it shows name, branch and time only.
  The pane beside the list has the whole path.
- `*` marks the repository that is open; `Enter` on it only goes back to
  its commit list.
- Beside the list, as in the branches views: the last 30 commits of what
  is checked out in the repository under the cursor and, under them,
  the files and the changes of the commit under the cursor of that
  pane. They are read in the background when the cursor rests on a row
  (a held `j` reads the row it stops on). Below 100 columns the panes
  are not drawn. A row whose folder is gone has empty panes.
- The panes work as those of the branches views: `j`/`k`, `PgUp`/`PgDn`,
  `g`/`G` move in the pane that has the keys; `/` filters the commits
  (in the whole history of that repository), finds a file in the Files
  column and text in the changes (`n`/`N`, `z`, `Z`), `:` goes to a
  line, `~`, `#`, `(` / `)` change how the changes are shown. Every
  border is dragged with the mouse; the sizes are this view's own and
  saved on quit (`splits.repos`, the Files column is `splits.files_pct`
  as everywhere).
- The Details pane at the bottom has the whole path, the branch, the URL
  of `origin` and when the repository was last opened from ghh.
- Menus (`.` on the pane that has the keys, or the right button where
  it is pressed): on a repository "Copy repository name", "Copy path", "Copy
  branch name", "Copy origin URL", "Copy all of the details", then "Open this
  repository", "Add a repository…", "Take off the list…"; on a commit of
  the commits pane "Copy full hash", "Copy subject" and "Filter the
  commits…"; on a file its menu of every view, the full path and "Open
  in editor" being those of the file in that repository; on the changes
  find, go to line and "Copy path:line"; on the Details pane the five
  copies.
- Two things the branches views have are not here, because they act on
  the repository that is open, not on the one looked at: cherry-pick of
  a commit (`c`) and "Find this file in history".
- Which repository is open is always on screen: its folder name is
  the first item of the status row in every view, one column in (at
  most 24 columns), the messages follow it after `  |  `; and the
  terminal's window or
  tab is titled `ghh — <name>`. On quit the title the terminal had is
  put back where the terminal keeps one (xterm's title stack);
  elsewhere the shell's prompt sets its own.
- A repository starts in the view it was left in, this one included: a
  ghh closed in the list of repositories opens on it the next time,
  and so does a switch to a repository that was left there.
- ghh started in a folder that is no git repository opens here and says
  so. Only Repos view and Options can be opened then: the others are gray
  in the first line, and `←` / `→` go between the two. Opening a
  repository from the list, or adding one with `A`, brings them all back.
- The list is filled by itself: every repository ghh is opened in goes
  on top, at a start and at a switch. The most recent 100 are kept. A
  run that replays keys (`--auto`) adds nothing. The repository that is
  open is always the first row, also after `A` added one or another ghh
  opened one.
- `a` takes any folder inside a repository and lists its root; `~` is
  the home folder, a path that is not absolute starts at the repository
  that is open. A folder that does not exist or is no git repository is
  refused in the popup, with the reason. One that is listed already only
  gets the cursor.
- A row whose folder is gone says `missing` (a deleted clone, a disk
  that is not mounted). It is not dropped by itself: `x` takes it off.
  `x` never touches the repository, only the list.
- A folder that is there and is no git repository (any more) is not
  listed: it is left out and taken out of the list's file when the view
  reads it.
- While a fetch, a pull, a push or a staging job runs the switch is
  refused (`Still working: Fetching all remotes. Try again when it is
  done.`): it would cut the job. A push holds it until it is over, its
  questions included: while it runs (`Push to origin/main in progress.
  Try again when it is done.`) and while its question is open, the
  force-push question after a refused push too (`Push to origin/main
  waits for your answer. Answer it, then switch.`); the question can
  come while the menu of the list is open. As long as the switch is
  refused, `Open this repository` in the menu is greyed out; the list
  itself can be browsed as always. When another ghh saved a session for
  the repository meanwhile, the question of a quit is asked first
  ([Start where you left](#start-where-you-left)).
- `--fresh` and `--previous-session` hold for the repository ghh was
  started in; `--yes` and `--save-local-settings` for every one opened
  in the run. The log file stays the one of the start.
- The list is `ghh-repos.json`, beside the settings file
  ([docs/SETTINGS.md](docs/SETTINGS.md#files)). The first time it is
  made of the repositories the settings file knows and that still exist.

## Start where you left

ghh remembers, per repository, where you were when you quit, and puts
you back there on the next start:

| What | Restored |
|---|---|
| view | the numbered view you quit in |
| commit list | the selected commit and the scroll position, the order (`O`), collapsed merges, the merge view you were inside |
| search | every input field, the file action and the full-history box: `/` then `Enter` runs it again. With `restore_search: true` the last search is run again on start, with its `n`/`N` position and the `z` filter; inside merge views the search of every view on the way in, each its own. Off by default: a search for a file or for code takes seconds to minutes on a large repository |
| branches and tags | sort (`O`), filter, the selected branch / tag of each list |
| stashes, undo | the selected line (when you quit in that view) |
| Files column | the file you picked, and with it the diff narrowed to that file: in the commit list's diff, and in the view you quit in (stashes, undo list, branches / tags; there with the commit it belongs to in the commits pane) |
| staging | a commit message you typed and did not commit |

- The view and the inputs are there at once; what needs the history (the
  selection, the merge view, the search, staging) follows when it has
  loaded — on a large repository a moment later. The selected commit
  does not wait for that: it is selected as soon as the part of the
  history already loaded has it (not for a session with a merge view,
  collapsed merges, a filter or another order: those wait).
- Moved in the commit list while the history was loading? Your place
  stays: the saved selection, merge view, collapsed merges, search and
  staging are not put over it, and the status line says
  `Session restore cancelled: you moved in the list.`
  The search inputs, the order and the other views are back all the same.
- The file picked in a Files column is picked again when its diff has
  been read: a moment after the row is there. Moved to another row
  meanwhile? Nothing is picked. A diff that no longer has the file (the
  uncommitted changes, after the file was committed or restored) shows
  all its files.
- What is gone by then — a rewritten commit, a deleted branch — falls
  back to the default for that one thing; the status line says
  `Session restored. No longer there: the selected commit.` How long the
  history took to load follows on the same line.
- With `restore_search: true`: a search with a file pattern over the whole repository of 20,000
  commits and more comes back a little later than the rest: git reads
  every branch for it while ghh is already usable
  ([File search on a large repository](#file-search-on-a-large-repository)).
- Not restored: open popups and help, a squash, move or edit in
  progress, which pane had the focus, the selected file in staging, how far a
  diff was scrolled.
- Kept in `.git/ghh/session.json` of the repository — state of this
  clone, not configuration.
- Turn it off: `restore_session: false` in the settings (nothing is read
  and nothing is written then). Skip it once: `ghh --fresh`.
- Several ghh on the same repository: each restores what was saved last
  and then runs on its own. The first to quit saves its session. One that
  quits after that — and so would replace a session it did not start
  from — asks first:

  ```text
  ┌ Quit ──────────────────────────────────────────────────────────┐
  │  Another ghh saved its session for this repository             │
  │  2 min ago (view: Staging, with a search).                     │
  │  Saving this one replaces it.                                  │
  │                                                                │
  │  > Quit, keep the other session                                │
  │    Quit, save this session   (the other is kept as previous)   │
  │    Cancel                    (stay in ghh)                     │
  └────────────────────────────────────────────────────────────────┘
  ```

  - An exit that cannot ask (`Ctrl+C`, a closed terminal, a signal)
    never replaces another's session: this one is not written then.
  - A replaced session is not lost: it is kept as the previous one, and
    `ghh --previous-session` starts from it.
  - `session_conflict` in the settings answers for you: `"ask"`
    (default), `"keep"` (theirs always stays), `"overwrite"` (the last to
    quit wins, no question).
  - How it knows: every saved session carries a stamp; a ghh remembers
    the stamp it started from and compares on quit — no clocks, no list
    of running programs. The check and the write happen under a lock
    file, so two that quit in the same moment are handled one after the
    other, and the file is written whole and moved into place.
  The undo list is shared between them: each reads the journal again
  before it records, undoes or shows anything, so a change made in one
  can be undone from the other and nothing one recorded is lost.
- `confirm_quit: true` in the settings asks `Quit ghh?` before `q` quits
  (Yes is preselected, so `q` `q` or `q` `Enter` quits; `Ctrl+C` never
  asks). Off by default.
- `advanced_git_user: true` in the settings (Options view: "Advanced git
  user"): every Yes / No question opens with Yes preselected, the DANGER
  ones too, so `Enter` drops a stash, resets or rewrites pushed commits.
  Wherever this README says "No preselected", that holds while the
  setting is off. 
  It is Off by default and adviced to stay so - danger confirmation questions are asked for a reason!

## Quick go (`:`)

`:` in the commit list opens a one-line bar on the lower border of the
list. Type where to go, `Enter` goes there, `Esc` closes the bar.

| Typed | Goes to |
|---|---|
| `42` | the row with that number (the number in front of each row; under the `z` filter, of the rows shown). A number no row has is looked for as a hash |
| `abc123` | the nearest commit with that text in its hash, message, author or date |
| `author bob`, `a bob` | the nearest commit by that author |
| `file main.rs`, `f main.rs` | the nearest commit that changed that file |
| `msg fix typo`, `m fix typo` | the nearest commit with that text in its message |
| `code parse_go(`, `c parse_go(` | the nearest commit that adds or removes that text in a file ([Search by code](#search-by-code)) |

- Nearest: the match with the fewest commits between it and the selected
  one, above or below; of two equally near the lower one.
- It is the search of `/` with one field filled and the others empty:
  `n` / `N` go on from the match, the matches are marked, `z` shows only
  them, and `/` opens with what was typed. ` OR ` and `*` work as they
  do there.
- Dropping the search: `Esc` in the list (any search that is kept, also
  one of `/`; inside a merge view the next `Esc` leaves the view), `Z`,
  or `:` and `Enter` with nothing typed. `Esc` in the bar closes only
  the bar.
- Nothing found: the bar says `no match` and stays open; the search of
  before is kept as it was.
- `↑` / `↓` in the bar bring back what it went to before, newest first
  (`history 2 / 7` beside the text); `↓` past the newest: what was typed.
  Kept per repository with the other earlier inputs (`input_history`);
  row numbers and texts that found nothing are not kept.
- A search for a file or for code on a large repository runs beside ghh, as from the
  popup: the list stays where it is and goes to the nearest match when
  git names the first ones.
- Inside a merge view the commits of that view are searched.
- With the focus in a diff pane (any view) the bar takes a line number:
  see the keys of the diff above.
- Also in the menus: "Go to row, hash, author, file…" on a commit,
  "Go to line…" in a diff.

## Shell (`!`)

`!` in any view opens your shell (`$SHELL`) in a popup over ghh, in the
folder of the repository. It is a real terminal: the shell's own
completion, history and prompt, colours, and programs that draw the
screen or ask questions (`vim`, `git rebase -i`, `git add -p`, `less`).

| Key | What it does |
|---|---|
| `!` | opens the popup; starts the shell when none is running |
| every key in the popup | goes to the shell, also `Esc`, `Tab`, `Ctrl+C` and `q` |
| `Ctrl+\` | hides the popup. The shell stays alive with everything in it; `!` shows it again as it was |
| `exit`, `Ctrl+D` in the shell | ends the shell and closes the popup |
| `Shift+PgUp`, `Shift+PgDn`, the wheel | scroll back what was printed (10000 lines are kept); any typed key returns to the end. In a program that has the whole screen the wheel is the arrow keys |
| paste | goes to the shell, as one piece when the shell asks for that |

The popup is a window for the mouse; nothing of this takes a key from
the shell:

| Mouse | What it does |
|---|---|
| drag the title | moves the popup |
| drag the left, right or lower border, or any of the four corners | resizes it; the shell is told its new size. A corner is also the cell beside it |
| `[-]` in the title, or a click beside the popup | hides it, as `Ctrl+\` |
| `[+]`, or a double click on the title | the next size: whole screen (the button is then `[=]`), lower half (`[o]`, the view stays readable above), back to where it was |
| `[x]` | asks "End the shell?", `Yes` selected: `Enter` or `y` ends it, `n` or `Esc` goes back into it. While a program runs in the shell (`vim`, a build) the question says so: what it has not saved is lost |
| a click on `! shell` at the end of the status row | shows a hidden shell, as `!` |

Place and size are kept while ghh runs, also for the next shell; they
are not saved for the next start of ghh.

The shell gets what was selected when it was started:

| Variable | Holds |
|---|---|
| `$GHH_HASH` | the selected commit |
| `$GHH_BRANCH` | the checked-out branch |
| `$GHH_FILE` | the selected file, relative to the repository |
| `$GHH_PATH` | the same file with its whole path |

`git show $GHH_HASH`, `vim $GHH_PATH`. A variable is missing when there
was nothing of its kind under the cursor. They are not updated while
the shell lives: `exit` and `!` gives a shell with the new ones.

When the popup is hidden or the shell ends, ghh reads the repository
again. The shells end with ghh.

Every repository has its own shell. Opening another repository
([`i`](#another-repository-i)) hides the shell and keeps it alive, with
what runs in it; `!` there starts or shows that repository's own
shell. Back in the first one, `!` shows its shell as it was left. In
the list of repositories `!` before the name says which ones have a
living shell.

It is a shell: a command can change or delete anything, ghh asks
nothing before it and `u` does not undo it. The reflog view (`6`) shows
where HEAD was.

Limits: no mouse clicks for programs inside the popup and no selection
by ghh (the terminal's own selection, in most terminals with `Shift`,
still works); `TERM` is `xterm-256color`; `Ctrl+\` cannot be typed into
the shell.

## Search inside a merge view

After `Enter` on a merge (or `\`) the list shows only what that merge
brought in. A search started there looks at those commits and nothing
else: the popup title reads "Search this merge view: N commits", `n`/`N`
and the `z` filter stay inside the view, suggestions come from its
commits, and a File search asks git for that merge only instead of every
branch (on a repository of 570,000 commits: 0.03 s instead of 3.5 s). The
result line says "this merge view only". No match there says so too;
`Esc`, then `Backspace` out of the view, and `/` `Enter` searches the whole
repository with the same input.

Every view has its own search: what is typed in the popup and what was
found. `Enter` on a merge in a searched list — filtered with `z` or not
— shows all the commits of that merge. The view starts with the search
of the list it was entered from: the same inputs in `/`, and those of
its commits that search had found as matches — marked, counted
(`Search 1/3`), walked with `n`/`N`; `z` filters the view to them.
Another search made inside is the search of that view only.

Leaving the merge view (`Esc`, `Backspace`, a click on the path above
the list, a jump with `m`) brings the list outside back as it was: its
inputs, its matches, the match `n`/`N` stood on, its `z` filter, the
same row — whatever was typed, searched, filtered or cleared (`Z`)
inside. Search Linus in the list, enter a merge and search Alexey, enter
a merge inside it and search Zhu: each `Backspace` shows the search of
the view you arrive in, Alexey, then Linus.

A reload (`r`, `O`, a pull) and a rewrite (edit, squash, move, commit)
keep all of it: the views, and the search of each, run again on the new
list. An edit or a squash inside a merge view gives that merge another
hash; the view is still the one of that merge. A File search over the
whole repository is run again too; on a large one its result comes a
little later ([File search on a large repository](#file-search-on-a-large-repository)).

## File search on a large repository

For a File search over the whole list git reads the history of every
branch. That takes time, and the time grows with the repository:

| Search (full history) | 570,000 commits | Linux kernel, 1.5 M commits |
|---|---:|---:|
| one file | 3.5 s | 11 s |
| a folder | 4.4 s | 20 s |
| a glob (`*.rs`) | 4.3 s | minutes |
| one file, "Full history" off | 0.5 s | 1 – 3 s |
| inside a merge view | — | under 0.1 s |

ghh does not wait for it. From 20,000 commits on, `Enter` in the search
popup closes the popup and git works beside ghh: the list, the diffs
and every other view stay usable, and the status line says
`Searching files… (6 s), Esc stops it`. The search before is cleared
when the new one starts, with its `z` filter, and the list goes to its
first row.

The matches are shown as git finds them, newest commits first: on the
Linux kernel the first one is selected within half a second, also for a
search that takes ten minutes to its end. The count grows meanwhile
(`Search 1/284…`), matches found later are marked where they belong in
the list, and the cursor is not moved again. No match is said in the
status line, when git is done.

- While git still reads: `n` / `N` walk the matches known so far and do
  not wrap around at the last or first of them; `z` (only matches)
  waits for the end.
- `Esc` in the commit list stops the search and keeps what was found:
  `Search 2/2532 (stopped)`. `Z` clears it, and a new search takes its
  place.
- Matches that arrive while a popup or another view is open wait:
  they are shown when you are back in the list (the status line says
  `File search done: the commit list shows it` when git has ended by
  then). Nothing moves under a question.
- A merge view entered meanwhile: the result is the one of the list
  outside; it is taken in whole when git is done, and is there on the
  way back. So is a search run again at start (`restore_search`).
- From 200,000 commits on the popup says it before you press `Enter`:
  `File search over 1,509,132 commits takes time. Esc stops it.`
- A merge is a match when it changed the file against its first
  parent, the diff ghh shows for it: the merge that brought a change of
  the file in. A merge of a branch that merely forked before the change
  is none (git names those too with its full history; on the Linux
  kernel 8,234 of 9,220 commits for `fs/ntfs/inode.c`).
- Faster: turn "Full history" off (merges that changed the file are
  then left out), name a file instead of a glob, or search inside a
  merge view.

## Search by code

Which commit added this function, which one removed it? `/`, the text in
the field "Changed code", `Enter`. Or `:` and `code parse_go(`. Found
are the commits that change how often the text is in a file, what
`git log -S` finds:

- The text is taken as it is: upper and lower case count, ` OR ` and `*`
  are part of it.
- A commit that only moves the text inside one file, or renames the
  file, is not found. Neither is a merge: the commits it brought in are.
- The diff of a match has the text in its find bar already: every place
  is marked, `]` / `[` go from one to the next, the Files column counts
  them per file. It goes with the search (`Z`, `Esc`); a text you type
  there yourself stays.
- `n` / `N`, `z`, the search inside a merge view and the kept search
  work as for every other field.

git has to read every change for it. The other fields are looked at
first and only the commits they leave are read:

| Search | Commits | Time | First match |
|---|---:|---:|---:|
| whole history | 2,500 | under 0.1 s | — |
| whole history | 570,000 | 2.6 s | 0.2 s |
| whole history, Linux kernel | 1.5 M | 85 s | as git gets to it |
| … one author | 1.5 M | 2 s | |
| … one year (Date from) | 1.5 M | 8 s | |
| … one folder (Modified file) | 1.5 M | 13 s | |

From 2,000 commits to read on it runs beside ghh, as a File search on a
large repository does: matches are shown as they are found, newest
first, the status line says `Searching code… 41% (12 s), Esc stops it`,
and `Esc` keeps what was found. ghh uses up to 8 `git` processes for it,
at most half the cores; on the Linux kernel they take about 1.4 GB of
memory while they run. From 200,000 commits on the popup says
`Code in 1,509,132 commits takes a while. Faster with a file.`

A kept code search is run again after a reload (`r`) and after a
rewrite inside ghh, whole: on a repository like the Linux kernel stop it
with `Esc` or drop it with `Z` when you do not need it any more.

## Search: clearing an input field

**Alt+Backspace** clears the field (on mac that's **Option+Delete**, the chord your
fingers already know). Why this one works when Ctrl/Shift+Backspace didn't:
terminals encode Alt+Backspace distinctly as an escape-prefixed byte (`ESC DEL`),
while most terminals collapse Ctrl+Backspace and Shift+Backspace into the same
byte as plain Backspace — the modifier physically never reaches the app.

Full clear roster, in reliability order:

```text
┌────────────────────────────────────┬──────────────────────────────────────────────┐
│               Chord                │                    Works                     │
├────────────────────────────────────┼──────────────────────────────────────────────┤
│ Alt+Backspace (mac: Option+Delete) │ virtually everywhere                         │
├────────────────────────────────────┼──────────────────────────────────────────────┤
│ Ctrl+U                             │ everywhere (plain 0x15)                      │
├────────────────────────────────────┼──────────────────────────────────────────────┤
│ Ctrl+Backspace / Shift+Backspace   │ only where the terminal reports the modifier │
├────────────────────────────────────┼──────────────────────────────────────────────┤
│ ✕ click                            │ everywhere with mouse                        │
└────────────────────────────────────┴──────────────────────────────────────────────┘
```

The `[ OR ]` and `[ clear ]` buttons after a field's text are reached
from the keyboard too: `→` at the end of the text goes to `[ OR ]`, `→`
again to `[ clear ]`, `←` comes back. `Enter` or `Space` presses the
focused button (here `Enter` does not run the search): `[ OR ]` adds
the joiner and the next term is typed at once, `[ clear ]` drops the
last alternative, then the field. Any other key is the field's again:
a letter is typed, `↑` / `↓` / `Tab` go to the next field. ` OR ` can
also simply be typed.

`Tab` and `↓` walk the popup from top to bottom: the fields, then —
while the File field has text — the file action (the one in use is
selected; `←` / `→` change it), the "Full history" checkbox (`Space` or
`Enter` ticks it), then the buttons `[ Search ]` `[ Cancel ]` `[ Reset ]`
`[ Help ]` (`←` / `→` between them). `Shift+Tab` and `↑` go back.

What the File field takes:

| Typed | Finds commits that changed |
|---|---|
| `/README.md` | the file at the top of the repository only |
| `/docs/DEVELOPMENT.md`, `/crates/ghh/src` | that path, from the top |
| `README.md`, `readme.md` | a file of that name in any folder |
| `docker/README.md` | that end of a path in any folder: `crates/ghh/docker/README.md` |
| `docs` | everything in a folder of that name, wherever it is |
| `*.md`, `note?.txt` | `*` any text, `?` one character |

Case never counts. A leading `/` is the fast search: git reads that
path only. Without it git looks into every folder: about twice the time
on a large repository (3.8 s against 8.5 s on 250,000 commits found),
and ten minutes instead of 14 seconds on the Linux kernel. A path taken
from the suggestions with `Tab` is written with its `/`.
On each commit found the file is picked in the
[Files column](#changed-files-beside-the-diff), where only the files
the search finds are underlined.

Discoverability: the popup's hint line opens with "Alt+Backspace/Ctrl+U: clear
field", and the Search help section lists it too.

## Statistics (`--stats`)

Print runtime, event-loop, rendering, commit-count, and application timing statistics when the app exits:

```sh
ghh --stats
```

## Search in the help (`/`)

`h` or `?` opens the help of the view or popup you are in (`F1` in the
message editors). `/` there finds an action or a key:

```text
┌ Commit List Help: 30 found ───────────────────────────────────────────[X]┐
│  ── In this view ──                                                      │
│> D          delete the selected commit from the branch: the commits      │
│             above it are applied again without it (asks first, No        │
│             …                                                            │
│             menu (.): Delete commit…                                     │
│  b / t      branches / tags: list, switch, create, rename, delete        │
│  ── Other views ──                                                       │
│  d          Branches and Tags: delete the local branch (asks; DANGER...  │
│  d          Staging: delete the untracked file or folder under the c...  │
│  ── FAQ ──                                                               │
│  1.63       How do I delete a commit?                                    │
│                                                                          │
│ [ OK ]                                                                   │
└ find: delete  Enter: keep  Esc: back ────────────────────────────────────┘
```

First what this view has, then the other views (each result names its
view), then the questions of the [FAQ](docs/FAQ.md). The selected result is
shown whole, with its entry in the menu (`.`) of the pane you came from. An
action that has no key is found too: `menu (.)` stands in place of the key.

| Typed | Finds |
|---|---|
| `delete commit` | every word must be there, in any order; case does not count |
| `D`, `space`, `f5` | a key: its entries first. A letter keeps its case |
| `key:D`, `key:ctrl+f`, `key:/ diff` | only entries of that key; more words narrow them |
| `blame`, `checkout`, `amend`, `remove` | words of other tools: what ghh calls it |

`Enter`, `↑` and `↓` end the typing and keep the results: then `j` / `k`
select, `Enter` or a double click shows the result at its place in its help
(a question: the answer), `Esc` goes back, one step at a time, and `/` types
again. `Enter` does not run the action.

## FAQ at the command line (`ghh faq`)

`ghh faq` prints the questions of [docs/FAQ.md](docs/FAQ.md) and the key or
option that answers each. It opens no repository and no screen, so it works
anywhere.

```sh
ghh faq                  # everything, by section
ghh faq stash            # rows that mention "stash" (case ignored)
ghh faq move conflict    # every word must appear: title, question or answer
ghh faq 3                # section 3
ghh faq 3.7              # one row
ghh faq -k E             # what does the key E do? (case kept: -k e is edit)
ghh faq stash --json     # the rows as a JSON array
```

Nothing found is not an error: it says so and exits with 0 (`--json` prints
`[]`). A directory that is really named `faq` opens with `ghh ./faq` or
`ghh --path faq`.

## Documentation

| | |
|---|---|
| [docs/FEATURES.md](docs/FEATURES.md) | every feature with a picture of the screen; also `ghh features` |
| [docs/FAQ.md](docs/FAQ.md) | questions and the key that answers each; also `ghh faq` |
| [docs/BRANCHES-AND-TAGS.md](docs/BRANCHES-AND-TAGS.md) | branches and tags: the lists, and how switching, deleting and undo will work |
| [docs/SETTINGS.md](docs/SETTINGS.md) | every settings key |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | how the code is put together, module by module, and why |
| [docs/STATS-FOR-NERDS.md](docs/STATS-FOR-NERDS.md) | measurements on four repositories, small to the Linux kernel: load time, memory, binary size |
| [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) | building, testing, adding a feature |
| [docs/CODING-STYLE.md](docs/CODING-STYLE.md) | the rules new code follows |

## Debug log (`F12`)

`F12` in any view shows what ghh did, newest at the bottom: which key did
what, which screen was opened, every message of the status line, what was
read, and how long each took. It opens while text is typed too; `F12` again
goes back. In a terminal that keeps `F12` for itself, `Ctrl+J` (or
`Ctrl+Shift+J`) does the same, except while text is typed.

```text
 DEBUG LOG  /: find  PgUp/PgDn: page  y: copy  w: save as  c: clear  Esc: close
┌ Debug log (58)  traces INFO+ ──────────────────────────────────── ↑ 39 older ┐
│09:05:37.309   1.78 s load    the history: all commits                        ▲
│09:05:41.130  75.4 ms key     b          branches                             ║
│09:05:41.205  76.0 ms screen  Commit list → Branches                          ║
│09:05:41.205          status  On main.                                        ║
│09:05:41.256  12.5 ms load    commits of main                                 █
│09:05:43.136   721 ms load    which branches and tags are merged              ║
│09:05:43.940          typed   3 keys typed                                    ▼
└────────────────────────────────────────────────────────────────── ↓ 12 newer ┘
 big-dummy-repo  |  Showing 40-46 of 58
```

| Kind | What it is | Its time |
|---|---|---|
| `key`, `click` | a key or a click, and what it does | until ghh was done with it |
| `typed` | keys typed into a text field: only how many, never which | |
| `screen` | from one screen to another | from the key to the first picture of the new screen |
| `status` | a message of the status line; `error` when it says that something failed | |
| `load` | something was read: commits, changes, the answer of a remote | the reading |
| `action` | an entry of a menu that was run, a commit made or rewritten | |
| `info`, `warning`, `error` | lines of the program itself | |

The second column is how long it took: yellow from 100 ms on, red from a second on. From 100 columns on
a key also names the screen it was pressed on.

`/` keeps only the rows with every word typed, of the kind or of the text:
`status`, `key branches`, `load main`; `slow` finds what took 100 ms and more.
`Enter` keeps the filter, `Esc` takes it off. `y` copies the rows listed, `c`
clears the list, `.` or a right click opens the menu. When there are more rows
than fit, the borders say how many are above and below, and a scrollbar shows
where you are.

### Save it to a file

`w` saves the rows listed, with a filter only those that match. The last row
asks where; a name in your home folder is offered and can be changed, `Tab`
completes a folder, `Enter` saves. A file that is there already is asked about
first. A relative path starts at the repository.

```text
Save as: ~/ghh-debug-big-dummy-repo-20261217-0945.txt   Enter: save  Esc: cancel
```

### Write it to a file or a pipe while ghh runs (`--debug-log`)

```sh
ghh --debug-log ~/ghh-events.txt         # follow it: tail -f ~/ghh-events.txt

mkfifo /tmp/ghh-events                   # a pipe: terminal 1
grep --line-buffered error < /tmp/ghh-events
ghh --debug-log /tmp/ghh-events          # terminal 2

ghh --debug-log >(gzip > events.gz)      # a program of the shell (bash, zsh)
```

Every event from the start on is a line, as on the screen but with the day. The
settings `debug.log_level` and `debug.log_events` apply, the filter of `/` does
not. A file is begun anew on each run; the name may have the date tokens of
`--logs`: `ghh-{YYYY-MM-DD-HH-mm}.txt`.

ghh never waits for who reads a pipe. Nobody there yet: it says so and goes on.
A reader too slow: the events that do not fit are left out, and a line says how
many. A reader that is gone: the writing ends, ghh stays.

A key has its line when ghh is done with it. If ghh should hang in one, look
into the log file of [`--logs`](#logging---logs): that has the key from before.

The last 5000 events are kept; the setting `debug.max_events` takes 2000 to
20000. Keys pressed in the [shell](#shell-) and in the debug log itself are not
recorded, and a password in the address of a remote is shown as `***`.

## Logging (`--logs`)

All events of the [debug log](#debug-log-f12) and `tracing` macro calls are
written to a log file in a consistent format when `--logs` is provided.

```sh
# in terminal 1
RUST_LOG=debug ./ghh --logs /tmp/gh.log

# in terminal 2 — tail the log live
tail -f /tmp/gh.log
```

Log level is controlled by `RUST_LOG` (default: `info`). Module-specific:
```sh
RUST_LOG=ghh::app=debug ./ghh --logs /tmp/gh.log
```

Add tracing calls anywhere in the code:
```rust
tracing::info!("commit modified: {}", hash);
tracing::debug!(screen = "staging", "file staged");
```

## Automation

Replay synthetic key presses for automated testing using `--automation-keys` and `--automation-delay`.

### `--auto-delay <ms>`
Inter-key pause (milliseconds) applied after every key press. Default: `0` (no delay).

```sh
just run --auto-delay 300
```

### `--auto <spec>`
Feed keys from a **comma-separated string** or a **script file**.

#### Inline CSV
Key names separated by commas. `SLEEP <ms>` and `KEY_PRESS_DELAY <ms>` are also accepted inline.

```sh
just run --auto "ARROW_DOWN,ARROW_DOWN,ENTER,SLEEP 500,ESC" --auto-delay 200
```

#### Script file (`.txt`)
Each line is one command. Pass the file path as the value.

```sh
just run --auto crates/ghh/testing/keys1.txt --auto-delay 300
```

Script syntax:

| Command | Example | Description |
|---|---|---|
| `KEY_PRESS <KEY>` | `KEY_PRESS ARROW_DOWN` | Emit a key press |
| `SLEEP <ms>` | `SLEEP 500` | Pause N milliseconds |
| `KEY_PRESS_DELAY <ms>` | `KEY_PRESS_DELAY 800` | Override inter-key delay from here on |
| `# comment` | `# navigate down` | Ignored |

### Key names

| Category | Names |
|---|---|
| Navigation | `ARROW_UP` `ARROW_DOWN` `ARROW_LEFT` `ARROW_RIGHT` `HOME` `END` `PAGE_UP` `PAGE_DOWN` |
| Control | `ENTER` `ESC` `BACKSPACE` `DELETE` `TAB` `SPACE` |
| Symbols | `SLASH` (`/` search) &nbsp; `BACKSLASH` (`\`) &nbsp; `COLON` (`:` go bar) &nbsp; `BANG` (`!` shell) &nbsp; `PIPE` (<code>&#124;</code> compare) &nbsp; `DOT` (`.` context menu) &nbsp; `QUESTION` (`?` help) |
| Function | `F1` … `F12` |
| Letters | `UPPER_A` … `UPPER_Z` &nbsp; `LOWER_A` … `LOWER_Z` |
| Digits | `DIGIT_0` … `DIGIT_9` |
| Ctrl combos | `CTRL_C` `CTRL_D` `CTRL_J` `CTRL_Q` `CTRL_S` `CTRL_Z` |

After all demo commands are replayed the app continues in normal interactive mode.

## License

MIT, see [LICENSE](LICENSE).

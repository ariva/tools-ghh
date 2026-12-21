# Architecture

How `ghh` (`crates/ghh`, package `tool-ghh`) is put together and why.
For what it does from the outside, see the [README](../README.md) and
[FAQ.md](FAQ.md); for building and testing, [DEVELOPMENT.md](DEVELOPMENT.md);
for the rules new code follows, [CODING-STYLE.md](CODING-STYLE.md).
Paths below are relative to `crates/ghh/src`.

The repository is a Cargo workspace with one member. The workspace form
is kept so the version, edition, license and dependency versions sit in
the root `Cargo.toml` (`[workspace.package]`, `[workspace.dependencies]`)
and a second tool can be added under `crates/` without moving anything.

## Shape

One binary, one UI thread, a few short-lived worker threads. Three
layers, each knowing only the ones below it:

```text
 terminal (crossterm)                    the repository
   keys, mouse, paste, resize              .git, working tree
        |                                        ^
        v                                        |
  main.rs  event loop                     git/  libgit2, gitoxide + the git command
        |                                        ^
        v                                        |
  app/input/   dispatch.rs, mouse.rs             |
        |                                        |
        v                                        |
  app/features/<x>.rs   impl App  ---------------+
        |      state changes, git calls, status message
        v
  app/state.rs  App  (the one state struct)  <-- worker threads, over mpsc channels
        |
        v
  ui/renderer.rs -> ui/screens/, ui/popups/      reads App, draws a frame
        |
        v
 terminal (ratatui)

  events/  + tracer.rs    every key, screen change and action -> log file and the in-app debugger
  settings.rs             pane splits and options: loaded at start, read again when a file changes, saved on a change and on quit
  settings_list.rs        every setting with its label, kind, range and text: what the Options view lists
```

- `git/` has no idea a TUI exists. Functions take a repository path and
  plain arguments and return `git::Result<T>`.
- `app/` owns all state and every decision. Behaviour is split by
  feature: each file under `app/features/` adds its own `impl App { … }`
  block, so "everything about stashes" is one file per layer.
- `ui/` only draws. It reads `App` and never calls into `git/`.
- Geometry lives in `app/layout.rs`, not in `ui/`, because mouse
  hit-testing and rendering must agree on where each pane is.

## Modules

| Path | What it holds |
|---|---|
| `main.rs` | CLI (`clap`), the non-interactive `--hash … --mod-*` path, terminal setup and restore, the event loop, the top-level `Error` |
| `git/commit_reader.rs` | the list row of a commit when the history is loaded: the object through gitoxide, parsed as libgit2 parses it; libgit2 as the fallback |
| `git/history.rs` | loading commits (streamed `git rev-list`), commit details, diff and stats, edit (`modify_commit`), squash, file search |
| `git/code_search.rs` | search by code: several `git log -S` beside each other, each on a part of the commits, their matches handed on in the order of the list |
| `git/compare.rs` | two revisions, or one and the files on disk: the patch between them up to a size, the numbers, where they parted; read beside the caller, git ended when nobody waits (`Reading`) |
| `git/conflict.rs` | a file in conflict as parts (shared text, conflicts with both sides), byte for byte; written back only over what was read; names of the sides, the diffs that explain them, a whole side, marking resolved |
| `git/reorder.rs` | moving a commit: a scripted `git rebase -i`, continue, abort |
| `git/staging.rs` | status, counters and the working tree patch (the `git` command: it walks a large work tree several times faster); stage / unstage as an `IndexJob` beside the caller (`git add`, `git reset`; one file unstaged by libgit2; all of the tree or of one folder), commit, per-file diff (libgit2); the untracked folders of a status (`untracked_folders`: no index entry below them) and the status with them folded (`fold_untracked`) |
| `git/hunks.rs` | one hunk or some of its lines staged or unstaged: cut out of the raw `git diff`, compared with the hunk on screen, given to `git apply --cached`; picked lines of an untracked file as a blob of their own (`git update-index --cacheinfo`) |
| `git/refs.rs` | branches and tags as a list (`for-each-ref`), merged / ahead-behind against the main branch, the last commits of a ref, checkout history; switch, create, rename, delete, upstream, stash and snapshot for a switch (`git` command) |
| `git/remote.rs` | fetch with prune, push, delete on the remote: `git` commands started with no terminal to prompt on |
| `git/web.rs` | the address of a remote as the pages of a web server (commit, branch, tag, pull request), every part checked or encoded; the number of a pull request out of a message |
| `git/watch.rs` | `repo_snapshot`: status, HEAD, branch and labels in one background reading |
| `git/stash.rs` | stash list, patch, stat, apply/pop/drop (git command) |
| `git/reflog.rs` | entries of a reflog, and which of their commits no ref reaches (git command) |
| `git/submodule.rs` | a git repository inside the working tree: reading it, what is in the way, making it a submodule (`git submodule add` on the folder), taking an uncommitted submodule back. `.gitmodules` is changed by section, file and index apart |
| `git/graph.rs` | classic lane engine; `compute_merge_points` (which merge brought a commit in) |
| `git/tree_layout.rs` | gitk-style layout for the focused view |
| `git/graph_engine.rs` | `GraphEngine` trait; `ClassicEngine`, `TreeEngine` |
| `git/put_into.rs` | what is staged put into any commit of the branch: the change made in the tree of that commit and of each one above it, the branch moved at the end |
| `git/raw_commit.rs` | a commit as the bytes git stores: the fields a rewrite changes, the rest kept; messages and names in another encoding read through git |
| `git/file_names.rs` | file names in patch text: the quotes and octal numbers git and libgit2 write for unusual names taken off, the path of a `diff --git` line |
| `git/models.rs`, `git/error.rs` | plain types (`CommitInfo`, `FileStatus`, …); `git::Error` |
| `app/state.rs` | the `App` struct, construction, cross-cutting helpers |
| `app/nav.rs` | `Navigator`: the stack of modes |
| `app/models.rs` | `Mode`, `ConfirmAction`, `CommitListView`, `VisibleRow`, … |
| `app/layout.rs` | pane regions, popup rectangles, hit tests |
| `app/input/` | `dispatch.rs` (keys), `mouse.rs`, `selection.rs` (mouse text selection), `clipboard.rs` |
| `app/features/` | one file per feature: `commit_list`, `history_load`, `search`, `edit`, `squash`, `move_commit`, `put_into`, `staging`, `conflict`, `submodule`, `diff_find`, `file_find`, `go`, `line_origin`, `working_tree`, `repo_watch`, `refs`, `pins`, `ref_actions`, `remote_actions`, `undo`, `options`, `repos`, `reflog`, `compare`, `views`, `stash`, `context_menu`, `web`, `shell`, `help`, `help_search` (reads its entries from the texts of `help`) |
| `app/editor/` | the multi-line editor shared by every message popup: edit mode and a vim-like view mode |
| `ui/renderer.rs` | picks what to draw for the current mode |
| `ui/screens/` | `commit_list`, `details`, `diff`, `staging`, `stash`, `refs`, `undo`, `options`, `repos`, `reflog`, `compare`, `debugger` |
| `ui/popups/` | `confirm`, `choice` (several answers and a name to type), `edit`, `search`, `squash_msg`, `context_menu`, `web`, `shell`, `help` |
| `ui/widgets/` | `text_input`: the single-line input used by search and edit |
| `events/` | `AppEvent`, `EventBus` (ring buffer of the last 5000 events, `debug.max_events`) |
| `tracer.rs` | `tracing` setup: log file plus a layer that forwards into the event bus |
| `settings.rs` | global and per-repository settings ([SETTINGS.md](SETTINGS.md)): files, merge order, the file of a repository found again after a move (`find_repo_file`), `changed_on_disk` |
| `settings_list.rs` | the list of settings (key, label, kind, range, default, text) and `get` / `set` by key; `app/features/options.rs` is the view over it |
| `recent.rs` | `ghh-repos.json`: the repositories ghh was opened in, most recent first; `app/features/repos.rs` is the view over it, `main.rs` (`open_app`, `close_app`, `switch_repository`) does the switch |
| `faq.rs` | `ghh faq`: parses the compiled-in [FAQ.md](FAQ.md), filters, prints text or JSON. CLI only: no `git/`, `app/`, `ui/` |
| `stats/` | timing collector and report behind `--stats` |
| `automation/` | `--auto`: scripted key input from a string or a file |

Every `mod.rs` is an index: declarations and re-exports only.

## Modes and navigation

The app is always in exactly one `Mode` (`app/models.rs`): `Normal`
(the commit list), `Search`, `Edit`, `Staging`, `Squash`,
`SquashMessage`, `Move`, `Stash`, `Refs`, `EditCommitMessage`,
`EditCommitField`, `Debugger`, `Confirm(action, yes_selected)`.

Modes form a stack in `Navigator` (`app/nav.rs`). Opening a screen or
popup pushes; Esc or Cancel pops back to whatever opened it; finishing
a whole flow (commit created, squash done) resets to the commit list.
No call site has to remember where to return to.

`app/input/dispatch.rs` reads the top of the stack and hands the key to
that mode's handler. The renderer does the same for drawing. Adding a
screen means one `Mode` variant, one handler, one render function.

## Loading history

History is loaded on a worker thread so the first frame appears at
once, even on a repository with hundreds of thousands of commits
(`app/features/history_load.rs`, `git/history.rs`):

1. `App::new` starts the loader and returns with an empty list.
2. The loader reads `git rev-list` output as a stream and sends three
   batches over an mpsc channel: a first page (500 commits), an initial
   batch (5 000), then the full history.
3. The event loop drains the channel between frames
   (`maybe_finish_history_load`) and swaps the list in, keeping the
   selection on the same commit.
4. Two more threads run beside it: one counts the commits
   (`rev-list --count`) so the total is known early, one writes git's
   commit-graph file so the next start is faster.

A reload runs the same loader (`reload_history`). After a rewrite made in
ghh (edit, squash, move, delete, `A`, `m`, commit) it is
`reload_after_rewrite`: merge views, collapsed merges and the cursor are
kept by hash, so they are first translated with the map old hash → new
hash the rewrite returns (`git::Rewritten`; for a rebase `git::replayed`
pairs them by order). It then waits up to 100 ms for the load, so a short
history is complete in the next frame and no empty list flashes up.

The ordered walk (`rev-list --topo-order`) prints its first line at once
only when the repository has a commit-graph. Without one git walks the
whole history first: ten seconds on the Linux kernel (1.5 million
commits). That is the first start of ghh in a repository, before step 4
has written the file, or a repository with `core.commitGraph=false`. The
loader then sends one batch before the three: the newest 500 commits in
git's default order (`git::load_newest_commits`, 33 ms on the kernel).
They are shown without a graph, the status line says why, and the first
ordered batch replaces them — it is not their continuation — with the
cursor kept on its commit. What needs the whole history is refused
meanwhile, as during any load.

The rank table for the default view is built on the loader thread, so
the UI thread never does a pass over the whole history. Graph prefixes
(the lane drawing) are computed lazily for the rows on screen and
extended as the user scrolls: keeping them for every commit costs
hundreds of megabytes on a large repository for rows nobody looks at.

Per-commit stats and diffs are also lazy, and never read on the UI
thread: two worker threads (`app/features/diff_preload.rs`) read them.
The UI thread writes what it wants into one shared request — the selected
commit, and the rows near the cursor — and overwrites it when the cursor
moves; there is no queue, so a held arrow key leaves nothing to work off.
The selected commit is taken before any other, and one of the two
threads reads nothing else, so it is never held up by a row read ahead.
Results come back over a channel and go into the caches once per loop
turn.

| When | Asked of the worker |
|---|---|
| the cursor lands on a commit | that commit, whole |
| the list is there (start, reload, restored session) | `preload_diffs` rows around the cursor (default 50) |
| the cursor has rested 150 ms | 20 rows each side, the side it moves to first |

A patch of more than 40 000 lines is not read ahead; its commit is read
when it is selected. Binary files are not described ahead (sizes and
pictures cost git calls and time): the patch is kept as git prints it,
shown at once, and replaced by the whole one when its commit is
selected. A commit's diff is computed once: the added and removed lines
are counted while the patch is written. The cache keeps the 400 commits (400 000 patch
lines) nearest to the cursor. The uncommitted changes row is still read
on the UI thread, after the cursor has rested 400 ms. These numbers are
the constants at the top of `diff_preload.rs`.

### Measured load times

2026-11-29, ghh 0.4.1 release build, git 2.43.0, Linux, Xeon W-1290
(20 threads), 128 GB RAM, file cache warm, both repositories with a
commit-graph. Median of three starts; the times say when a batch left
the loader thread, counted from its start.

| | big-dummy-repo | Linux kernel |
|---|---|---|
| size on disk | 386 MB (pack 289 MiB) | 6.7 GB (pack 6.54 GiB) |
| commits on HEAD | 568 506 | 1 509 117 |
| objects | 2 296 073 | 12 043 736 |
| refs | 1 023 | 957 |
| first page (500 commits) | 12 ms | 48 ms |
| initial batch (5 000) | 50 ms | 138 ms |
| full history | 3.07 s | 9.15 s |
| UI thread taking the full list in | 122 ms | 387 ms |

The list is usable from the first page on; the full history is what
searching, jumping to the bottom and rewriting wait for. Without a
commit-graph (the very first start; the kernel's history in a scratch
repository with `core.commitGraph=false`) the 500 newest commits came
after 33 ms, the first ordered page after 10.2 s and the full history
after 17.2 s.

Measured with `--stats` (the `startup.history.*` lines). A run with
`--auto` keeps no session: none is read, none is written. `--fresh`
alone only skips the restore; an interactive run still saves on quit.
An interactive test run (tmux) takes `--no-save`, and `--config-dir
<scratch folder>` when it needs settings or a list of its own: it then
leaves nothing in the user's list of repositories, settings or sessions.

```bash
script -qec "./target/release/ghh --path <repo> --fresh --stats \
  --auto 'SLEEP 25000,SLEEP 300,SLEEP 300,SLEEP 300,SLEEP 300,LOWER_Q'" run.log > /dev/null
grep -aE 'startup\.history.*(worker|ui_apply)' run.log
```

Not measured: a cold file cache, macOS, a slow or network disk.

## Following the repository

While the commit list or the staging screen is shown, `App::maybe_poll_repo`
(`app/features/repo_watch.rs`) starts one background reading every
`watch_secs` (`git::repo_snapshot`: `git status`, a size-and-mtime
stamp of the changed files and the index, HEAD, branch, labels). The
event loop picks the result up between frames and applies only what
differs from the screen:

| Differs | Applied |
|---|---|
| nothing | nothing |
| file list | row 0 (`set_working_tree`); in staging its file list, cursor kept on the file (`apply_outside_change`) |
| stamp only | the row 0 patch is dropped and loaded again, in staging the diff of the selected file; scroll kept |
| labels, HEAD the same | `ref_labels` swapped |
| HEAD | a notice on the status line; `r` runs `reload_history`, the same background loader as at startup. With `watch_reload` the watch runs it itself: when two readings in a row have the same HEAD, the reading is not `busy` (a rebase or the like under way, `index.lock` held) and `App::list_idle` (commit list on screen, nothing over it, no job running); once per HEAD |

One reading at a time; the wait before the next is at least ten times
what the reading took, so a large working tree is polled less often.
An in-app change starts its own reading, which replaces a pending one;
the staging keys that change the index discard a pending reading, so an
older picture never lands on top of a newer one.
The status is always read whole (`--untracked-files=all`). With the
setting `staging_untracked: "folders"` (the default) the lists fold it themselves: a
reading carries the folders git knows no file of
(`RepoSnapshot::untracked_folders`), `StagingState::show_rows` makes the
rows from `all_files` (the tree, which the commit and stash checks ask)
for the folder the list stands in (`inside`), and row 0 keeps its folded
list in `WorkingTreeState::folded`. git cannot list one level of an
untracked folder, so there is no second reading for a folder gone into.
The staging screen reads nothing itself: it opens from the list of the
last reading (`StagingState::from_files`), `App::refresh_staging` starts a
reading with the counters (`git::repo_snapshot_with_stats`) and
`reading_landed` takes it. `Space` moves the one file in the list without
a reading (`files_after_toggle`); `execute_commit` asks the index
(`git::has_staged_changes`) instead of trusting the list.
`Space`, `a` and `A` do not write the index on the UI thread: they start a
`git::IndexJob` (a `git add` / `git reset` child on a thread; unstaging one
file is libgit2 on the thread), kept in `App::staging_job` and taken in by
`maybe_finish_staging_job` each turn of the main loop. One job at a time:
`App::index_busy` refuses the staging keys that write, and every popup or
editor that ends in a change (`write_mode_open`) takes only `Esc`. A job is
stopped with SIGTERM, never killed: git then removes `index.lock` itself.
No file-system watcher: polling needs no dependency and no per-directory
watch.

## The commit graph

Three list views, cycled with `l` (`L` backwards): focused (gitk-style, the default),
graph (classic lanes) and simple (no graph). The two graph views sit
behind one trait, `GraphEngine` (`git/graph_engine.rs`), so the list
code does not care which is active:

- `ClassicEngine` (`git/graph.rs`): each branch takes the first free
  column.
- `TreeEngine` (`git/tree_layout.rs`): lanes ordered by a rank table,
  long-range merges cut with arrows instead of crossing the screen.

Both have a collapse-aware pass, because a merge's side branch can be
folded away and the lanes of the visible rows must still connect.

"Which merge brought this commit in" (`m`) is one pass over the loaded
history (`compute_merge_points`): mark the first-parent chain of HEAD,
then flood-fill ancestors from each chain commit, oldest first. The
README explains the idea with a picture.

## Rewriting history

Three ways, chosen by what can go wrong:

| Action | How | Why |
|---|---|---|
| Edit message, author, date | libgit2: recreate the commit and every descendant with the same trees | no patch is re-applied, so it cannot conflict |
| Squash | libgit2, same technique | a contiguous range, trees kept: cannot conflict |
| Staged changes into an older commit | libgit2, same technique; the change is merged file by file into every tree from that commit up | index and files are not touched; a change that does not fit is refused before anything is written |
| Move a commit | a real `git rebase -i` with a scripted todo | reordering re-applies patches and can conflict; git's own rebase leaves the standard state behind, so the user can finish with ghh or with plain git |

Rules that hold for all of them:

- Nothing is rewritten without a `Mode::Confirm`. Actions that destroy
  something (`ConfirmAction::is_dangerous`) show DANGER and default to
  No. `--yes` skips the prompts and exists for scripts and tests.
- The branch ref is moved last, after every new commit exists.
- Edit and squash copy a commit above the changed one byte for byte, also
  a message that is not UTF-8 and header lines of other tools
  (`git/raw_commit.rs`). Only its parents are new, and its signature is
  left out: it would not be valid. A commit on a side branch that does
  not have the changed one keeps its hash.
- The edited commit gets only the fields that were changed. When it names
  another encoding than UTF-8, git converts the rest of its text with
  them; where git cannot, only the date can be edited.
- Preconditions are checked first and reported as a `git::Error`
  variant: clean working tree for a move, no merge commits in a squash,
  a contiguous range. Squash decides that by the parents of the commits,
  not by their place in the list: a range with a parallel branch beside
  it would lose changes. A branch that starts inside the range is
  refused for the same reason.
- The commits to recreate come from `git rev-list --ancestry-path`
  (`chain_above`): libgit2 sorts the whole history first.
- Stash pop and drop check that `stash@{n}` still points at the hash
  that was listed, because the index shifts when another terminal adds
  a stash.

The same edit is available without the UI: `ghh --hash <h>
--mod-commit/--mod-author/--mod-email/--mod-date`.

## libgit2, gitoxide and the git command

All three are used on purpose.

- libgit2 (`git2`): reading objects, the diff of a commit or of one
  file, staging, and the rewrites above. In-process, no parsing.
- gitoxide (`gix`, pinned to one version: it has no 1.0 yet): one job,
  reading the commits when the history is loaded
  (`git/commit_reader.rs`). On eight threads it reads the 1.5 million
  commits of linux in a third of the time libgit2 needs, which takes
  the load from 9.5 s to 6 s (3.0 s to 1.7 s on 570,000 commits). Only
  its object database is used: the commit object is parsed in ghh, the
  way libgit2 parses it (subject, author name, time), so the list is
  the same letter for letter — proven over every commit of linux by
  the ignored test `both_readers_agree_on_a_whole_repository`. What
  gitoxide cannot open or read, libgit2 reads, silently. It is not
  used for anything else: it has no patch text, no index editing, no
  reset, and is no faster for diffs or status. What the load costs
  today, time and memory: [STATS-FOR-NERDS.md](STATS-FOR-NERDS.md).
- A hidden setting for diagnosis, in no list, example or settings doc:
  `"history_reader": "libgit2"` in the settings file (under `defaults`
  or a repository) makes libgit2 read all commits again, as before
  gitoxide. `"gitoxide"` or nothing is the default. The debug log
  (`F12`) and the log file say which library read
  (`history: N commits read by gitoxide`).
- The `git` command: streaming `rev-list` for the history (faster than
  walking in-process on large repositories and easy to read in
  batches), `rebase`, `stash`, file-history search, `commit-graph
  write`, and every reading of the whole working tree (`status`,
  `diff --numstat`, `diff`): libgit2 stats each file on its own on one
  thread, 0.7 s per reading on a repository of 100k files where `git`
  needs 0.05–0.3 s; they run with `--no-optional-locks`. These are
  things git does better or that libgit2 does not offer.

So `git` must be on `PATH` at run time. `git/reorder.rs` sets
`GIT_EDITOR=true` so a rebase never opens an editor behind the TUI.

## Errors

Each layer that can fail has a `thiserror` enum: `git::Error`,
`automation::Error`, and `main.rs` wraps both plus terminal I/O. Inside
the UI an error never ends the program: the feature code turns it into
the status line (`"Move error: …"`). Only start-up failures and the
non-interactive path reach `main`, which prints the message and exits
with code 1.

Settings are the exception by design: an unreadable or corrupt file
falls back to defaults and a failed save is ignored. Settings must
never block start or exit.

## Events, logging, debug log

Every key, screen change, status message, reading and action is an
`AppEvent` sent through the `EventBus` (`events/`). The bus keeps the last
5000 (`debug.max_events`) in memory for the debug log (`F12`, `Ctrl+J`) and
writes each one through `tracing`. Where they come from
(`app/features/debug_log.rs`):

- keys: `process_key` logs each with what it does (the name given to
  `mark_perf_action`, else the help of the view) and then how long it took;
  text typed into a field is only counted.
- screens: when `current_screen` is another one after a key; the main loop
  (`draw`) adds the time of the first frame.
- status messages: `log_status` compares the message with the last one
  before each frame. Code that sets `status_message` does nothing for it.
- readings on a thread: `being_read` names those under way; one that ended
  is an event. The thread measures itself with `events::timed`. A new one
  is added to `being_read`.
- `push_perf_metric` timings: those worth a row (`timing_row`).

`--debug-log` writes the rows of the debug log to a file or a pipe
(`events/stream.rs`). `stream_events` hands over what came since the last
frame; a thread writes, behind a queue of 10000 lines. The main loop never
waits for it: a full queue drops lines and counts them. The stream moves to
the new `App` when the repository is switched.

Events go to the log file: none may carry a password or typed text.
`without_passwords` cleans messages and traces on the bus; a `tracing` call
that prints what git said about a remote has to call it itself.
`tracer.rs` sets up the log file and a layer that forwards ordinary
`tracing::info!` calls back into the bus, so the debug log and the file
show the same stream. The bus's own log target is filtered out of that
layer to avoid a loop.

Nothing may print to stdout or stderr while the TUI is up; it would
corrupt the screen.

## Settings

`settings.rs`. A global file `~/.config/ghh/ghh-settings.json`, one file
per repository beside it (`repos/<name>-<hash>.json`) and an optional
`.ghh-settings.json` in the repository. Merge order, later wins, field
by field: built-in defaults, global `defaults`, the repository's file,
the local file, global `overrides`. Pane splits are stored as percentages
so a saved layout fits any terminal size. Every key is described in
[SETTINGS.md](SETTINGS.md).

`settings_list.rs` lists every setting once: key (`splits.refs.list_pct`),
label, kind, range, default, text. `get` and `set` reach a setting of a
`RepoSettings` by that key (through its JSON form), so three things need
no code per setting: the Options view (`app/features/options.rs`), the
reload of a file somebody else changed (`App::reload_settings_if_changed`)
and the save, which writes only the settings whose value in the program
differs from `Settings::on_file`, what the files said when last read.
`App::apply_settings` is the one place the running program takes values
from `settings.resolved`.

## Terminal handling

`main.rs` enters raw mode and the alternate screen, enables mouse
capture and bracketed paste, and restores all of it through a guard on
every exit path, including SIGINT, SIGTERM, SIGQUIT and SIGHUP. When
the terminal has the kitty keyboard protocol it is turned on too
(`DISAMBIGUATE_ESCAPE_CODES`), so `Ctrl+Shift+Enter` (message editor)
and `Shift+Enter` differ from `Enter`;
not in a `--auto` session, where no terminal answers the support
question and crossterm would wait two seconds for it. A
watchdog ends the process if the event loop stops responding for five
minutes, so a hung instance cannot hold a terminal forever. `--ascii`
(or `GHH_ASCII=1`) draws the graph without Unicode box glyphs.

## Testing

Unit tests sit in the file they test. Three kinds:

- pure logic: layout math, graph engines, key parsing, search queries;
- git operations against a throw-away repository created in a temp
  directory (stash, reorder, history);
- screens: build an `App` on a temp repository, feed keys, render into
  ratatui's test backend and assert on the buffer.

`--auto` replays keys against the real binary for end-to-end runs, and
`--stats` prints timings on exit; the `just bench*` recipes combine
them. See [DEVELOPMENT.md](DEVELOPMENT.md).

## Known shortcuts

- `build.rs` shells out to `git` and `date` for the version stamp;
  outside a checkout the hash is `unknown`.
- History is held in memory as one `Vec<CommitInfo>`. Fine at 500k
  commits; there is no paging to disk.
- Search runs over the loaded list, so it sees what the loader has
  delivered so far.
- Moving a commit is limited to commits above the newest merge on the
  current branch.

## Not built

- Remotes: no fetch, pull or push.
- Branch management, merging, cherry-picking.
- Windows support (not tried).

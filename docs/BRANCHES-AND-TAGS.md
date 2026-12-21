# Branches and tags

How ghh lists branches and tags, and how switching, creating, renaming,
deleting and undoing work. The screen is being built in phases; this page
describes the whole design and says for each part whether it is in the
tool today.

| Part | Status |
|---|---|
| Lists, columns, filter, sort, pins, preview, details | built |
| Local branches: switch (local, remote, previous), uncommitted changes, create, rename, delete, upstream | built |
| Undo of those: `U` for the newest, the undo list (`u`) for any of them | built |
| Tags: check out (detached), create, delete, rename, with undo | built |
| From the commit list: branch or tag at the selected commit, refs at a commit | built |
| Lists follow changes made outside; branches of other worktrees marked | built |
| Remote actions: fetch with prune, push, delete on the remote, undo of that delete | built |
| Merge or rebase the checked-out branch with any branch or tag | built |
| Compare two of them, or one with a commit or the uncommitted changes | built |
| Cherry-pick of a commit of the commits pane, with its conflicts; filter of that pane | built |

A part marked planned is the agreed design, not yet in the tool; where a
section mixes both, the planned bits say so.

- [Looking](#looking): [open](#open-the-screen) · [columns](#columns) · [filter](#filter) · [sort](#sort) · [pin](#pin) · [preview and details](#preview-and-details) · [keys](#keys-today)
- [Changing](#changing): [switch](#switch) · [remote branch](#check-out-a-remote-branch) · [uncommitted changes](#uncommitted-changes) · [create, rename, delete](#create-rename-delete) · [tags](#tags) · [confirmations](#confirmations)
- [Merge and rebase](#merge-and-rebase)
- [Compare](#compare)
- [Cherry-pick](#cherry-pick): [a conflict](#a-conflict-of-a-cherry-pick) · [filter the commits](#filter-the-commits)
- [Remote](#remote): [fetch](#fetch) · [pull](#pull) · [push](#push) · [delete on the remote](#delete-on-the-remote)
- [Undo](#undo)
- [Rules that always hold](#rules-that-always-hold)

## Looking

### Open the screen

In the commit list press `b` for branches or `t` for tags. It is one
screen with three lists: local branches, remote branches, tags. In the
first line of the screen the branches are view `2` and the tags view `3`,
so `2` or `3` opens them from the commit list, from staging and from the
stashes as well. Local and remote branches share `2`: the title of the
list names both, the one on screen in brackets and then in words
(`[Local 4]  Remote 12 · Local branches`),
and `2` or `b` pressed again, or a click on the other name, shows the
other one. From another view `2` / `b` always open the local ones.

```text
│ ghh │ 1 List  2 Branches  3 Tags  4 Staging  5 Stashes  6 Reflog  i Repos  u Undo  o Options  │  Enter: switch  -: previous  │  n: branch  t: tag  R: rename  d: delete  …
┌ [Local 4]  Remote 2 · Local branches · sort: updated ─────────────────────┐┌ feature/search · last 3 commits ───────────┐
│      Name             Updated          Author         Upstream  Merged    ││+ fd073e6 2026-11-26 22:46 Ned  search: tabs │
│  * ● main             2026-11-26 22:46 Arunas         =         main      ││+ 924595a 2026-11-26 22:46 Ned  search: OR…  │
│>     feature/search   2026-11-25 23:29 Ned Flanders   ↑1 ↓0     no +2     │└─────────────────────────────────────────────┘
│      fix/null-pointer 2026-11-21 10:39 Summer Smith   none      yes       │┌ Changes [0% - 1/42] ────────────────────────┐
│  -   release/0.4      2026-11-20 13:46 Arunas         none      yes       ││commit fd073e6  Ned Flanders  2026-11-26 22:46│
│                                                                           ││search: tabs                                 │
│                                                                           ││ src/search.rs | 12 ++++++---                │
│                                                                           ││+    let tabs = Tabs::new();                 │
└ * current   - previous   ● pinned ────────────────────────────────────────┘└─────────────────────────────────────────────┘
┌ Details ──────────────────────────────────────────────────────────────────────────────────────────────────────────────────┐
│refs/heads/feature/search  fd073e6   upstream: origin/feature/search (1 to push, 0 to pull)                                │
│Not merged into main: 2 commits only here, 3 behind.                                                                       │
│Last: 2026-11-25 23:29  Ned Flanders  search: tabs                                                                         │
└───────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┘
On main. Previous: release/0.4.
```

### Columns

The bottom border of the list explains the signs in front of the names,
only those the list has right now: `* current`, `- previous`,
`w in a worktree`, `● pinned`, `◆ to compare`.

The name has the colour of its sign: marked to compare magenta, current
green and bold, previous yellow, pinned cyan. A ref with several signs
takes the first of these (`main`, current and pinned, is green). A branch
in another worktree keeps the plain colour: magenta is the mark's.

| Column | Meaning |
|---|---|
| marker | `*` the checked-out branch, `-` the branch that was checked out before it (the key `-` switches back to it; Details says so), `w` checked out in another worktree (not switched to or deleted from here; Details names the path); after it `●` for a pinned ref (`+` with `ghh --ascii`), then `◆` for the one [marked to compare](#compare) (`#` with `--ascii`) |
| Name | `main`, `origin/main`, `v0.4.0` |
| Updated | date and time of the last commit, local time; for an annotated tag, when it was tagged |
| Author | author of the last commit; for an annotated tag, the tagger |
| Upstream (local) | `=` in step with the branch it tracks, `↑2 ↓1` two to push and one to pull, `gone` the remote branch was deleted, `none` tracks nothing. Yellow: it tracks a remote branch of another name (`input-probe` tracking `origin/main`), and `w` [asks where to push](#a-branch-that-tracks-another-name) |
| Local (remote) | the local branch that tracks this remote branch, `none` when there is none |
| Kind (tags) | `annot` annotated (own message and tagger), `light` lightweight |
| Remote (tags) | is the tag on the remote? `yes`: the remote has it, on the same commit. `no`: only here (`w` pushes it). `differs`: the remote has a tag of that name on another commit. `…`: the remote was asked and has not answered. `?`: it did not answer (Details says what git said; `r` asks again). `-`: the repository has no remote |
| Merged (branches), In main (tags) | is everything on this branch already in the main branch — for a tag: is the tagged commit in the main branch? `main`: this is the main branch. `yes`: every commit of it is in the main branch — deleting it loses nothing. `no +7`: not merged, 7 of its commits are not in the main branch (the commits pane marks them `+`). `no`: not merged, and this git cannot count (older than 2.41). `…`: still being counted. The count is always shown whole (`no +1234`); from 100 000 on in thousands (`no +123k`) |
| Last commit | subject of the last commit, when the pane is wide enough |

- A narrow pane drops columns from the right: the last commit first, then
  the author, then the upstream column. Name, date and Merged stay.
- Merged shows `…` for a moment: it is counted in the background, branches
  before tags, so the list never waits for it. A repository with a
  thousand tags takes a second or two to fill the tag column.
- The main branch is what the remote calls its main branch
  (`origin/HEAD`), else `main`, else `master`. The setting `main_branch`
  names another one, see [SETTINGS.md](SETTINGS.md).
- With git older than 2.41 Merged says `yes` or `no` without the count.
- Remote is the only column that needs the network: one
  `git ls-remote --tags` to the remote a push goes to (the only remote,
  else `origin`), in the background, the first time the tags are shown.
  The answer is kept while the screen is open; `r`, a fetch (`f`), a push
  and a delete on the remote ask again. Nothing can prompt behind the
  screen: a remote that wants a password it cannot get is a `?`.
  With the setting `tags_remote_check: false` nothing is asked and the
  column is not shown, until `r` in the tags list asks by hand (see
  [SETTINGS.md](SETTINGS.md)).

### Filter

`/` and type. Every word must appear in the name, the author or the last
commit subject; case does not matter. The list narrows with each letter.

```text
┌ [Local]  Remote · Local branches · filter: search ned · sort: updated ────┐
│>     feature/search     2026-11-25 23:29  Ned Flanders   ↑1 ↓0     no +2  │
│      feature/search-ui  2026-11-12 16:02  Ned Flanders   =         yes    │
└───────────────────────────────────────────────────────────────────────────┘
Filter: search ned█   Enter: keep  Esc: clear
```

The line has a cursor, and so has the name in every popup of these views
(new branch, new tag, rename, upstream): `←`/`→` move it, `Home`/`End`
(or `Ctrl+A`/`Ctrl+E`) go to the ends, `Ctrl+←`/`Ctrl+→` step by word,
`Backspace`/`Delete` remove at the cursor, `Ctrl+U` clears the line,
`Ctrl+V` pastes at the cursor. A text longer than the field scrolls with
the cursor. In a popup the cursor starts after the proposed name.

`Enter` keeps the filter and gives the keys back; `Esc` clears it. While
the filter is typed into, letters are text: `q` does not quit and `h`
does not open help.

### Sort

`O` goes through three orders:

| Order | First |
|---|---|
| updated (default) | the ref with the newest commit |
| name | alphabetical |
| recently checked out | the branches you were on last, newest first; the rest by update |

The cursor stays on its ref when the order changes.

### Pin

The main branch is the first row in every order. Other branches and tags
can be pinned under it: `Space` pins the selected one, `Space` again
unpins it. The cursor goes along, and nothing is asked. The key works
while the list has the focus; the menu of the ref (`.`, right click) has
"Pin to the top" and "Unpin" too. A `●` in front of the name marks what is
pinned.

Each list shows three parts, each in the order chosen with `O`:

1. what is always on top: the main branch of the repository (see
   [columns](#columns): it may be `develop`), then `main`, then `master`; in
   the remote list those of every remote (`origin/main`, `fork/main`). It
   cannot be unpinned. Only the exact name counts, not `feature/main`.
2. what you pinned
3. the rest

- Tags are pinned by hand only.
- The filter hides a pinned ref that does not match, the main branch too.
- A pin follows a rename made in ghh and the undo of it. A deleted branch or
  tag keeps its pin: brought back with `U`, or made again under the same
  name, it is pinned.
- Pins are kept in `.git/ghh/pins.json`: for this clone, not committed, also
  there with `--fresh`. With `--no-save` nothing can be pinned, and ghh
  says so.

### Preview and details

- Right pane: the last 500 commits of the selected ref (`/` there
  [filters them](#filter-the-commits) through its whole history). This is the ref's
  own history: a branch that is not merged has no rows in the commit
  list, but it has them here. `+` marks a commit that is not in the main
  branch. `Tab` moves the focus there, then `j`/`k`, `p`/`P`, `g`/`G`
  move the cursor: one commit is always selected, the newest at first.
- Under it, the Changes pane: the Files column with the files of the
  selected commit and, right of it, its header, stat and diff, read in
  the background. A merge shows what it brought into the branch (the
  difference to its first parent), as the commit list does. `Tab` once more goes to the Files column: the same keys
  pick a file, and only its changes are shown (`All files`: everything
  again); a click on a file does the same. `Tab` again focuses the diff
  and the same keys, `PgUp`/`PgDn` among them, scroll it; the mouse wheel
  over it too. A click on a commit selects it.
- `v` is remembered for each of the three lists on its own — hide the
  panes for local branches and remote branches and tags still show them —
  through every view switch and after a restart (`side_panes` in the
  settings).
- `v` hides both right panes and shows them again; on a terminal narrower
  than 100 columns they are hidden and the list has the whole width.
- Bottom pane: full ref name, commit, what it tracks and how far it is
  from it, whether it is the branch you are on or the previous one, the
  last commit — and the Merged cell of the selected line in
  a sentence, so the short form in the list needs no guessing:

  ```text
  Is Merged: no +27 commits of v2.4.1 are not in main (marked + in the commits pane).
  main has 310 commits that v2.4.1 does not have.
  ```

  `Is Merged: yes — every commit of release/0.4 is in main; deleting
  release/0.4 loses none.` · `Is Merged: main — this is the main branch; the
  others are measured against it.` The value has the colour of its cell
  in the list (`yes` green, `main` cyan); for a ref that is not merged
  the whole line is yellow. A tag with `no +N` usually sits on a
  release or hotfix branch that was never merged back.
- A tag is not merged, it points at one commit, so its line is about
  that commit, and a second line says what the Remote cell means:

  ```text
  In main: yes — the tagged commit is part of main.
  On remote: no — origin does not have v0.4.1; w pushes it.
  ```

  `In main: no — the tagged commit is not in main: +27 commits up to it
  are missing there (marked + in the commits pane).` · `On remote: yes —
  origin has v0.4.1 on the same commit.` · `On remote: differs — origin
  has a tag v0.4.1 on another commit, a1b2c3d.` · `On remote: ? — origin
  did not answer (r asks again): …`

### Keys

| Key | Action |
|---|---|
| `b` / `t` (commit list) | open on local branches / on tags |
| `-`, `U` (in every view) | switch to the previous branch; undo the last branch change |
| `u` | the undo list |
| `Enter` | switch to the branch; check out the tag |
| `M` | [merge or rebase](#merge-and-rebase): bring the checked-out branch and the selected branch or tag together |
| `c` | cherry-pick the commit selected in the commits pane into the checked-out branch — see [Cherry-pick](#cherry-pick). While a cherry-pick or a revert is unfinished, in every view: continue or cancel it |
| `.` on the list, right click on a ref | the menu of the ref (a right click selects it first): copy the name, copy the details, pin or unpin (not for the main branch) · `apply`: switch · `create`: new branch, new tag, rename · `remote`: upstream, push · `deletes`: delete, delete on the remote. Only what the kind of ref has (a remote branch: no rename, upstream or push). Every entry is the key written beside it and asks as that key does. A right click on the Details pane: "Copy details", the whole text of the pane |
| `.` on the commits, right click on a commit | the menu of the commit selected in the commits pane, in three sections, the lower two named on the line above them: copy the full hash, copy the subject, copy the diff (once it is read) · `apply`: cherry-pick · `find`: filter the commits |
| `\|` | mark to compare; on another one: compare the two — see [Compare](#compare) |
| `B`, `T`, `R`, `d`, `^` | new branch, new tag, rename, delete, upstream — see [Changing](#changing) |
| `f`, `w`, `X` | fetch, push, delete on the remote — see [Remote](#remote) |
| `2`, `b` | branches; pressed here: the other of local / remote (also a click on its name in the title of the list) |
| `3`, `t` | tags |
| `←` `→` | previous / next view, around both ends; a click on a name in the first line goes there |
| `1`, `4`, `5` | commit list / staging / stashes: the numbered views work from every one of them |
| `j`/`k`, `↑`/`↓`, `PgDn`/`PgUp`, `p`/`P`, `g`/`G` | the pane that has the focus: move in the list, select a commit, scroll the changes |
| mouse drag on a border | resize: list / right panes, commits / changes, details; saved on quit (`splits.refs`) |
| `Tab` | focus: list / commits / files / changes of the selected commit |
| `v` | hide / show the commits and the changes |
| `/` | filter the refs; with the focus on the commits: [filter the commits](#filter-the-commits). `Enter` keeps it, `Esc` clears it |
| `O` | sort |
| `Space` | [pin](#pin) the branch or tag to the top of its list, or unpin it |
| `y` | copy the name |
| `r` | read the lists again |
| `Esc`, `Backspace` | on the commits: their filter off first; from the commits or the changes: back to the list; then clears the filter of the refs; then back to the commit list |
| `h` / `?` | help |

The first line of the screen names only the keys that act on the list
shown: on remote branches there is no `w`, `R`, `d` or `^` (a remote
branch is not pushed, renamed or deleted locally, and tracks nothing), on
tags no `^`. Pressed there anyway, they say so on the status line. With
the focus in the commits, the files or the changes (`Tab`), it names the
keys of that pane instead.

Mouse: a click selects a ref or focuses a pane, a double click on a ref
is `Enter` (switch to it), the wheel moves the selection in the list and
scrolls the commits. Text is selected by dragging over it (a double click on text: the word); `Ctrl+C` copies it, a key or the wheel drops it.

The lists are read when the screen opens and after every change made
here. A branch or tag created, moved or deleted in another terminal shows
by itself within a few seconds (the background check of the repository,
setting `watch_secs`); the cursor stays on its ref. `r` reads them at once.

## Changing

### Switch

`Enter` on a branch switches to it. With a clean working tree nothing is
asked: a switch loses nothing and `-` takes it back. `-` works in the
commit list too and goes to the branch you were on before.

```mermaid
flowchart TD
    A[Enter on a ref] --> B{rebase / merge<br>in progress?}
    B -- yes --> B1[Refused: the status line says why]
    B -- no --> C{ref still where<br>the list shows it?}
    C -- no --> C1[List reloaded, nothing done]
    C -- yes --> D{kind of ref}
    D -- local branch --> G
    D -- remote branch --> E{local branch<br>tracking it?}
    E -- yes --> G
    E -- no --> E1[Proposes a local branch: name filled in,<br>editable / detached checkout / cancel]
    E1 -- create --> E2{name free<br>and valid?}
    E2 -- no --> E1
    E2 -- yes --> G
    E1 -- cancel --> Z[Nothing changed]
    E1 -- detached --> F
    D -- tag --> F[Confirm: detached HEAD,<br>commits made there belong to no branch]
    F -- yes --> G
    F -- no --> Z
    G{uncommitted<br>changes?}
    G -- no --> S[git switch]
    G -- yes --> H[Choice popup]
    H -- stash and switch --> H1[git stash push -u] --> S
    H -- take along --> S
    H -- discard --> H2[DANGER confirm, default No]
    H2 -- yes --> S2[snapshot kept for undo,<br>git switch --discard-changes]
    H2 -- no --> Z
    H -- cancel --> Z
    S -- ok --> R[Lists and history reloaded<br>status: On X. Previous: Y]
    S2 --> R
    S -- git refuses --> X[Nothing changed: git's message shown;<br>a stash made in this flow is put back]
```

### Check out a remote branch

`Enter` on `origin/feature/search` when no local branch tracks it: ghh
proposes to create one.

```text
┌ Check out origin/feature/search ───────────────────────────────────┐
│                                                                    │
│  No local branch tracks it yet.                                    │
│                                                                    │
│  Local branch: feature/search█                                     │
│                                                                    │
│  > Create it, tracking origin/feature/search, and switch           │
│    Check out detached (no branch)                                  │
│    Cancel                                                          │
│                                                                    │
│  ↑↓ choose   type the name   Enter accept   Esc cancel             │
└────────────────────────────────────────────────────────────────────┘
```

- The name is the remote branch name without the remote; `Enter` accepts.
- The name is taken by a local branch that tracks something else: the
  popup says so and proposes `feature/search-2`. A name git does not
  accept, or one that exists, is refused with the reason under the input;
  the popup stays open.
- A local branch already tracks it: no popup, ghh switches to it and says
  how far behind it is.

### Uncommitted changes

A switch with uncommitted changes asks what to do with them first.

```text
┌ Switch to feature/search ──────────────────────────────────────────┐
│                                                                    │
│  You have uncommitted changes: 1 staged, 2 unstaged, 1 untracked.  │
│                                                                    │
│  > Stash them, switch        (kept in the stash list)              │
│    Take them along           (git refuses if they clash)           │
│    Discard them and switch   DANGER: changes are lost              │
│    Cancel                                                          │
│                                                                    │
│  ↑↓ choose   Enter accept   Esc cancel                             │
└────────────────────────────────────────────────────────────────────┘
```

- "Stash them" is preselected. The stash is not applied by itself on the
  new branch; the status line says it exists and `S` lists it.
- "Discard" asks once more in a DANGER popup with No as the default, and
  ghh keeps a snapshot of the changes so the undo can bring them back.
- When git refuses the switch after ghh stashed, the stash is put back.

### Create, rename, delete

| Key | Action |
|---|---|
| `B` | new branch at the selected ref (a branch, a remote branch or a tag): type the name, then "Create" or "Create and switch to it" |
| `R` | rename a local branch, also the checked-out one |
| `d` | delete a local branch |
| `^` | set or change what a local branch tracks; an empty name removes it |
| `X` | delete the branch on the remote — see [Remote](#remote) |

`B`, `R` and `^` open the same popup as above: one line to type and the
answers under it. A name that is taken or that git does not accept is
refused with the reason; nothing is changed until a name is accepted.
A branch at any commit: in the commit list, `.` (or right click) on the
commit, "New branch here…".

"Commits only on this branch" in the flow below means commits reachable
from no other branch, remote branch or tag: exactly what would become
unreachable. A branch whose commits are also on `origin/…` is deleted
with the plain confirm.

```mermaid
flowchart TD
    A[d on a local branch] --> B{checked out?}
    B -- yes --> B1[Refused: switch away first]
    B -- no --> C{commits only<br>on this branch?}
    C -- no, merged --> D[Confirm, default Yes:<br>merged, nothing lost]
    C -- yes, N commits --> E[DANGER confirm, default No:<br>N commits become unreachable]
    D -- yes --> F[git branch -d]
    E -- yes --> G[git branch -D]
    D -- no --> Z[Nothing changed]
    E -- no --> Z
    F --> H[Status: Deleted X, was abc1234. U: undo]
    G --> H
    H --> I{exists on<br>the remote?}
    I -- yes --> J[Status adds: origin/X still exists, D deletes it]
    I -- no --> K[Done]

    R[X on a branch with a remote] --> S[DANGER confirm, default No:<br>deletes origin/X for everyone]
    S -- yes --> T[git push origin --delete X, in the background]
    S -- no --> Z
    T -- ok --> U[Lists reloaded]
    T -- fails --> V[Nothing changed: git's message shown]
```

### Tags

| Key | Action |
|---|---|
| `Enter` on a tag | check it out: detached HEAD, said in the confirm |
| `T` | new tag at the selected ref — a branch, a remote branch or another tag. Type the name, then "Create lightweight tag" or "Create annotated tag", which asks for its one-line message next |
| `R` on a tag | rename it: the new name holds the same tag, an annotated one keeps its message |
| `d` on a tag | delete it, after a confirm with No as the default |
| `B` on a tag | a branch at the tagged commit |
| `X` on a tag | delete it on the remote — see [Remote](#remote) |
| `w` on a tag | push it |

Tag changes are local: a tag that was pushed keeps its name, and its
existence, on the remote. The popups say so. A tag at any commit: in the
commit list, `.` on the commit, "New tag here…". Planned: a multi-line
message for annotated tags.

### Confirmations

| Action | Popup | Default | Says |
|---|---|---|---|
| Switch, clean tree | none | — | status line: `On X. Previous: Y` |
| Switch, uncommitted changes | choice | Stash and switch | how many files are staged, unstaged, untracked |
| Discard changes and switch | DANGER confirm | No | which files lose changes |
| Check out remote branch, no local one | proposal | Create local branch | what it tracks; name taken or invalid |
| Check out a tag, or detached | confirm | Yes | detached HEAD and what that means |
| Create branch, rename, upstream | popup with a name to type | first answer | where it points; name taken or invalid |
| Delete merged local branch | confirm | Yes | tip commit; nothing lost |
| Delete unmerged local branch | DANGER confirm | No | how many commits become unreachable |
| Delete the main branch | DANGER confirm | No | that it is the main branch |
| Undo | confirm | Yes | the change taken back, when it was made, what comes back |
| Push a branch or a tag | confirm | Yes | where to, how many commits or "first push"; that `U` can undo it only when it creates the branch or tag there |
| Push a branch that tracks a remote branch of another name | choice | "Push as `origin/<its own name>`" | that the names differ (yellow), how many commits would go where; per answer what it does and whether `U` can undo it |
| …and "Push into `origin/main`" there, when that is the main branch | DANGER confirm | No | that it is the main branch, the commits that go into it, that `U` cannot undo it |
| Delete on the remote (branch, tag) | DANGER confirm | No | gone for everyone using the remote; what is local stays |
| Undo of a delete on the remote | DANGER confirm | No | it is pushed back; needs the network |
| Undo of a push that created the branch or tag | DANGER confirm | No | it is deleted on the remote again; needs the network |
| Fetch | none | — | status line: what was updated, new, pruned |
| Delete local tag | confirm | No | tagged commit; a pushed tag stays on the remote |
| Create tag, rename tag | popup with a name to type | first answer | where it points; name taken or invalid |

## Merge and rebase

`M` on a branch, a remote branch or a tag — or "Merge or rebase…" in its
menu — brings it together with the branch you are on. Only the checked-out
branch changes, the one under the cursor is read.

```text
┌ feature/search and main ─────────────────────────────────────────────┐
│                                                                      │
│  main has 3 commits feature/search has not.                          │
│  feature/search has 2 of its own.                                    │
│  Coming in: "tune limits", "add lib", …                              │
│                                                                      │
│  > Rebase feature/search based on main                               │
│    Merge main into feature/search                                    │
│    Cancel                                                            │
│                                                                      │
├──────────────────────────────────────────────────────────────────────┤
│  My 2 commits go on top of main, with new hashes.                    │
│  Preselected: my commits are not on the remote yet.                  │
│  git rebase main                                                     │
│                                                                      │
│  ↑↓ choose   Enter accept   Esc cancel                               │
└──────────────────────────────────────────────────────────────────────┘
```

The text under the line is about the answer the cursor is on; its last
line is the git command.

| Checked out | Selected | Answers |
|---|---|---|
| a work branch | main, or any other branch or tag | rebase based on it, merge it in |
| the main branch | anything | merge it in. Never a rebase: it would rewrite main |
| a branch without commits of its own | one that is ahead | move forward (`git merge --ff-only`), or merge with a merge commit (`--no-ff`) |

- Merge is on top when one of your commits is on a remote branch already
  or is a merge; else rebase. A rebase of commits that the remote branch
  of your branch has asks once more (DANGER, No preselected): the next
  push has to be a force-push.
- A branch made from main that shall now be based on `develop`: commits of
  main would come along. ghh counts them and offers "only my 2 commits"
  first (`git rebase --onto develop main`), then "all 5 commits".
- The selected local branch is behind its remote: the popup says so, and
  that the remote one (`b`) has the rest.
- Uncommitted changes are stashed and put back. A move forward leaves them
  alone unless it has to write one of their files.
- It runs in the background, then says
  `Rebased feature/search based on main: 2 commits (now 9a1c44d). U: undo`.
  `U` puts the branch back where it was.
- A conflict is the one of a pull, with its own title and words: see
  [a conflict](#a-conflict). `M` here or `F` in any view goes on with it.
- Which branch is the main one: the `main_branch` setting, else what the
  remote says, else `main` or `master`.

Refused, with the reason on the status line: the branch you are on,
nothing to bring in, a detached HEAD, no commit in common, an operation or
a network command that is not finished. Not offered: a squash merge, and
rebasing a branch that is not checked out.

## Compare

In the menu of a branch or a tag: "Compare with the branch you are on",
"Compare with the uncommitted changes", "Mark to compare". `|` marks too, and
on another branch, tag or commit it compares the two; on the marked one it
unmarks. While something is marked the menu has only what is about the mark.
The view they open
is described in the [README](../README.md#compare-two-commits-or-branches).

## Cherry-pick

`c` copies one commit onto the branch that is checked out
(`git cherry-pick <commit>`). The commit is pointed at in the commits
pane: select a branch (local or remote) or a tag, `Tab` to its commits,
put the cursor on one — `/` [finds it](#filter-the-commits) — and press
`c`. The same from the commit's menu (`.` or a right click on it):
"Cherry-pick into the current branch…", in a section of its own under
the copy entries. `c` and `.` act on the commit selected in the pane
also while the focus is on the list of refs (the newest commit of the
ref, until the cursor in the pane is moved); the question names the
commit before anything happens.

```text
┌ Confirm ───────────────────────────────────────────────────┐
│                                                            │
│  Cherry-pick into main?                                    │
│  7c1d2aa "search: tabs"                                    │
│  (Ned, 2026-12-01 10:12)                                   │
│  from origin/feature/search                                │
│  Your 2 uncommitted changes are stashed first              │
│  and put back afterwards.                                  │
│                                                            │
│    Yes       No                                            │
└────────────────────────────────────────────────────────────┘
```

- Yes is preselected. A commit the branch already has can be picked
  again (after a revert): the question says `main already has this
  commit: picking it makes a second copy.` and No is preselected.
- Uncommitted changes are stashed before the pick and put back when it
  ends, whichever way. A stash that does not go back stays in the stash
  list and the status line names it (`S`).
- The copy keeps everything of its source but parent and hash: author,
  author date and message as git does, and committer and committer date
  too, which plain `git cherry-pick` replaces with you and now. So the
  copy stands in a list sorted by date where its source stands. The
  setting [`cherry_pick_committer`](SETTINGS.md) changes that:
  `"keep_date"` names you with the date of the source, `"git"` you and
  now. A pick continued after a conflict follows it as well; a revert is
  always your own commit. A signature is never copied: when git signs
  your commits, it signs the copy with your key, and a host may then
  show it as not verified because the committer is somebody else —
  `"git"` is the value for that.
- It runs in the background: `Cherry-picking 7c1d2aa into main… (1 s)`,
  then `Picked 7c1d2aa into main (now 3f9e2b1). U: undo`. The screen
  stays on the branch and the commit, for the next one.
- The commit changes nothing here (the branch already has its changes, or
  only its own side was taken in every conflict): no empty commit is made
  — `Nothing picked: with 7c1d2aa the result is the same as main.`
- `U` puts the branch back where it was (one entry in the undo list:
  `Cherry-picked 7c1d2aa on main`).

Not picked, with the reason on the status line:

| Situation | Status line |
|---|---|
| the commits pane is not on screen (`v`, or under 100 columns) | `The commits are not shown (v, or a terminal of 100 columns): no commit to act on.` |
| the selected branch is the checked-out one | `main is the branch you are on: its commits are already here.` |
| a merge commit | `7c1d2aa is a merge: not picked. Its commits can be picked one by one.` |
| detached HEAD | `Not on a branch (detached HEAD): nothing to cherry-pick into.` |
| a rebase, merge, … in progress | `Cannot cherry-pick: a rebase is in progress. Finish or abort it first.` |
| a pull unfinished | `A pull is unfinished: F continues or aborts it first.` |

```mermaid
flowchart TD
    A[c] --> B{cherry-pick unfinished?}
    B -- yes --> K[Conflict popup]
    B -- no --> B2{commits pane on screen?}
    B2 -- no --> B3[Says: the commits are not shown]
    B2 -- yes --> C{detached, operation in progress,<br>a merge, the branch you are on?}
    C -- yes --> C1[Refused: status line says why]
    C -- no --> D[Question: commit, branch,<br>what happens to uncommitted changes]
    D -- no --> Z[Nothing changed]
    D -- yes --> E[stash if anything is uncommitted;<br>git cherry-pick, background]
    E -- changes nothing --> E1[taken back; stash back;<br>Nothing picked]
    E -- git refuses --> E2[stash back; git's reason; nothing changed]
    E -- conflict --> K
    E -- done --> R[stash back; undo entry; lists reload;<br>Picked ... U: undo]
    K -- decide later --> L[red notice on every status line;<br>c reopens] --> K
    K -- resolve them --> Q[The files in conflict, one after the other] --> K
    K -- continue, offered when none is left --> R
    K -- cancel the pick --> M[git cherry-pick --abort; stash back;<br>as before c]
```

### A conflict of a cherry-pick

The same steps as for a [pull](#a-conflict): resolve the files, here or in
your editor, and continue.

```text
┌ Cherry-pick into main: conflict ───────────────────────────┐
│                                                            │
│  7c1d2aa "search: tabs" (Ned)                              │
│  stopped on a conflict.                                    │
│  In conflict: src/search.rs, src/ui/list.rs                │
│  Resolve them here, or in your editor and mark each        │
│  resolved in staging (4, Space).                           │
│                                                            │
│  > Resolve them      (2 files, opens the first)            │
│    Cancel the pick   (everything as it was before)         │
│    Decide later      (c reopens this)                      │
│                                                            │
└────────────────────────────────────────────────────────────┘
```

- Continue takes the place of "Resolve them" when no file is in conflict
  any more. It makes the commit, with the message of the picked one.
- Cancel the pick: `git cherry-pick --abort`, then the stash back. The
  branch, the files and the uncommitted changes are exactly as before
  `c`.
- Decide later (`Esc`): every status line says, in red, `Cherry-pick
  into main is unfinished (stopped on a conflict). c: continue or
  cancel`.
- `c` reopens the popup from every view while the pick is unfinished. In
  staging, where the last file was just marked resolved, `c` and `Enter`
  (there: commit) do the same: no commit message is typed for a commit
  git would refuse.
- Meanwhile nothing else moves the branch: no commit and no stash from
  staging, no switch, pull, reset, edit, squash or move.
- ghh closed in between: what it needs is in `.git/ghh/pick.json` (the
  branch, where it was, the stash, the commit). The next ghh shows the
  notice at once. Continued or aborted in a shell meanwhile: `c` tidies
  up (the stash goes back; a pick that went through gets its undo
  entry).

A revert (`R` on a commit in the commit list, "Revert commit…" in its
menu) goes the same way with `git revert`: the question is `Revert on
main?`, the popup `Revert on main: conflict` with "Cancel the revert",
the notice `Revert on main is unfinished (stopped on a conflict). c:
continue or cancel`, the undo entry `Reverted 7c1d2aa on main`. The same
`pick.json` holds it, with `"operation": "Revert"`. What it does not
revert:

| Case | Status line |
|---|---|
| the row of the uncommitted changes | `No commit selected.` |
| a merge commit | `7c1d2aa is a merge: not reverted. git cannot tell which side to take back.` |
| detached HEAD | `Not on a branch (detached HEAD): nothing to revert on.` |
| a pull of ghh unfinished | `A pull is unfinished: F continues or aborts it first.` |
| a rebase, merge, cherry-pick, revert in progress | `Cannot revert: a rebase is in progress. Finish or abort it first.` (for ghh's own: `c continues or cancels the cherry-pick.`) |
| the commit is not on the branch any more | `7c1d2aa is not on main: not reverted.` |
| its changes are gone already | `Nothing reverted: without 7c1d2aa the result is the same as main.` (after the try; nothing changed) |

### Filter the commits

`/` with the focus on the commits pane opens the filter of that pane on
the status row (`Filter commits: …`); with the focus anywhere else `/`
is the filter of the refs.

- What matches: every word typed must be in the subject or the author
  of the commit, whatever the case, or be the start of its hash.
- It looks through the whole history of the selected ref, read beside
  the UI, and shows the newest 500 commits that match. The title of the
  pane says what was found: `feature/search · "null": 4`, `"fix": 500+`,
  `"xyz": none`, and `searching…` while git still reads (on a very large
  repository a text that matches nothing takes some seconds).
- The pane narrows as you type, the cursor on the newest match; `↑` /
  `↓` move it meanwhile. `Enter` keeps the filter and gives the keys
  back to the pane (`c` picks the commit found); `Esc` clears it.
- The filter belongs to the pane: select another ref and the same text
  filters that one. `Esc` on the pane drops it. It is kept in the
  session with the filter of the refs.

## Remote

Three keys talk to the remote. Each command runs in the background: the
screen stays usable, the status line names what is running
(`Fetching all remotes… (3 s)`), and the result replaces it when it is
done. One runs at a time; a second one is refused until the first ended.
Nothing can ask for a password behind the screen: a command that would
need one fails with git's message instead.

| Key | Action |
|---|---|
| `f` | fetch all remotes, with tags, pruning remote branches that are gone there; works in every view, not only here |
| `F` | pull into the checked-out branch: fetch its remote, then fast-forward; works in every view |
| `w` | push the selected local branch or tag |
| `X` | delete the selected branch or tag on the remote |

### Fetch

`f` asks nothing: it only updates what this repository knows about the
remotes. The status line then says `Fetched: 2 updated, 1 new, 0 pruned.`
The title of the remote list says how fresh it is —
`Local 14  [Remote 19] · Remote branches · sort: updated · fetched 3 h ago (f)` — because
that list is only as true as the last fetch.

### Pull

`F` brings the checked-out branch up to date with the branch it tracks.
It works from every view. ghh fetches that remote in the background,
looks at how the two branches stand, and does what needs no decision:

| Here | On the remote | What `F` does |
|---|---|---|
| nothing new | nothing new | `Already up to date with origin/main.` |
| new commits | nothing new | `Nothing to pull: main is 3 ahead of origin/main` — `w` pushes |
| nothing new | new commits | fast-forward, no question: `Pulled 5 commits into main from origin/main (fast-forward, now 7c1d2aa). U: undo` |
| new commits | new commits | the branches diverged: one question, rebase or merge — see [both have new commits](#both-have-new-commits) |

```mermaid
flowchart TD
    A[F] --> B{detached HEAD, or a rebase /<br>merge in progress?}
    B -- yes --> B1[Refused: the status line says why]
    B -- no --> C{branch tracks<br>a remote branch?}
    C -- no --> C1{same name exists<br>on the remote?}
    C1 -- no --> C2[Says so; ^ in the branches view sets an upstream]
    C1 -- yes --> C3[Confirm: track it and pull?]
    C3 -- no --> Z[Nothing changed]
    C3 -- yes --> D
    C -- yes --> D[Fetch that remote, in the background]
    D -- fails --> D1[git's message, nothing changed]
    D -- ok --> E{what it tracks<br>still there?}
    E -- gone --> E1[Says so, nothing changed]
    E -- yes --> G{new commits<br>here / there}
    G -- none / none --> G1[Already up to date]
    G -- here only --> G2[Nothing to pull: N ahead]
    G -- both --> G3[Question: rebase / merge / cancel]
    G -- there only --> H{uncommitted changes in<br>files the pull rewrites?}
    H -- no --> I[Fast-forward]
    H -- yes --> H1[Choice: stash, pull, put back / cancel]
    H1 -- cancel --> Z
    H1 -- stash --> I
    I --> R[History reloads; status: Pulled N commits ... U: undo]
```

Uncommitted changes are never lost by a pull:

```mermaid
flowchart TD
    A{uncommitted changes?} -- no --> X[nothing to protect]
    A -- yes --> C{in files the pull rewrites?}
    C -- no --> C1[left alone: they are still there after the pull]
    C -- yes --> C2[asked: stash, pull, put back / cancel]
    C2 -- cancel --> Z[nothing changed]
    C2 -- stash --> E[stashed, pulled, stash applied again]
    E -- applies --> G[your changes are back, on top of what came in]
    E -- does not apply --> H[the pull is done; your changes stay in the stash list,<br>the status line says so: S shows them]
```

```text
┌ Pull main ───────────────────────────────────────────────────────────┐
│                                                                      │
│  main and origin/main have diverged:                                 │
│  3 only here, 5 only on origin/main.                                 │
│  Coming in: "search: tabs", "fix null in parser", …                  │
│                                                                      │
│  > Rebase main based on origin/main                                  │
│    Merge origin/main into main                                       │
│    Cancel                                                            │
│                                                                      │
├──────────────────────────────────────────────────────────────────────┤
│  My 3 commits go on top of origin/main, with new hashes.             │
│  Preselected: my commits are not on the remote yet.                  │
│  My 2 uncommitted changes are stashed first and put back afterwards. │
│  git rebase origin/main                                              │
│                                                                      │
│  ↑↓ choose   Enter accept   Esc cancel                               │
└──────────────────────────────────────────────────────────────────────┘
```

- There is no "discard my changes" answer: a pull throws nothing away.
- A branch that tracks nothing: when the remote has a branch of the same
  name, ghh proposes to track it and pull (one confirm); otherwise it
  says so, and `^` in the branches view sets an upstream.
- What the branch tracks was deleted on the remote: said, nothing changed.
- Refused before anything runs: a detached HEAD; a rebase, merge,
  cherry-pick, revert or bisect in progress; another network command
  still running.
- `U` undoes the pull: the branch goes back to the commit it was on
  (`git reset --keep`, so uncommitted changes stay). Refused when the
  branch has moved since. The commits stay on the remote; `F` brings
  them again.
- Only the remote of the tracked branch is fetched (`f` fetches all).
- From a shell the same is `git fetch origin` and
  `git merge --ff-only origin/main`.

#### Both have new commits

Your branch and the remote one have each moved on. That is the one real
choice of a pull, so ghh asks — once, with the likely answer on top.
Under the answers it says what the one under the cursor does, why it is
preselected, and the git command:

```text
┌ Pull main ─────────────────────────────────────────────────┐
│                                                            │
│  main and origin/main have diverged:                       │
│  3 only here, 5 only on origin/main.                       │
│  Incoming: "search: tabs", "fix null in parser", …         │
│  Your 2 uncommitted changes are stashed first              │
│  and put back afterwards.                                  │
│  Rebase is preselected: your commits are not shared yet.   │
│                                                            │
│  > Rebase my 3 commits onto origin/main                    │
│    Merge origin/main into main   (one merge commit)        │
│    Cancel                                                  │
│                                                            │
└────────────────────────────────────────────────────────────┘
```

What is on top, first rule that applies:

| Rule | On top | The popup says |
|---|---|---|
| git's `branch.<name>.rebase` or `pull.rebase` is set | what it says (`false` = merge) | `Preselected: pull.rebase = true in git's config.` |
| ghh setting `pull_mode` is `rebase` or `merge` | that one — and when nothing speaks against it, no question at all | `Preselected: pull_mode = rebase in ghh's settings.` |
| one of your commits is a merge commit | merge (a rebase would flatten it) | `Preselected: 1 of my commits is a merge.` |
| one of your commits is already on another remote branch | merge (a rebase would rewrite a shared commit, and its explanation says so) | `Preselected: 1 of my commits is on the remote already.` |
| otherwise | rebase | `Preselected: my commits are not on the remote yet.` |

- Uncommitted changes are stashed before a rebase or a merge and put
  back afterwards; the popup says so before you answer.
- The rebase or merge runs in the background:
  `Pulling main: rebasing main based on origin/main… (1 s)`.
- Done: `Pulled 5 commits into main from origin/main (your commits
  rebased on top, now 7c1d2aa). U: undo` — `U` puts the branch back at the
  commit it was on before, also after a rebase.

#### A conflict

A rebase or merge that cannot go on stops, and ghh says where:

```text
┌ Pull main: conflict ───────────────────────────────────────┐
│                                                            │
│  The rebase with origin/main stopped on a conflict.        │
│  In conflict: src/search.rs, src/ui/list.rs                │
│  Resolve them here, or in your editor and mark each        │
│  resolved in staging (4, Space).                           │
│                                                            │
│  > Resolve them      (2 files, opens the first)            │
│    Abort the pull    (everything as it was before)         │
│    Decide later      (F reopens this)                      │
│                                                            │
└────────────────────────────────────────────────────────────┘
```

```mermaid
flowchart TD
    K[Conflict popup] -- decide later --> L[Popup closes; every status line says the pull is unfinished;<br>F reopens the popup]
    L --> K
    K -- resolve them --> Q[The files in conflict, one after the other] --> K
    K -- abort --> M[git rebase --abort / git merge --abort] --> M1[stash put back] --> M2[Everything as before the pull]
    K -- continue, offered when none is left --> O[git rebase --continue / the merge is concluded]
    O -- the next commit conflicts --> K
    O -- done --> P[stash put back]
    P -- applies --> R[Pulled ... U: undo]
    P -- does not apply --> R2[Pull done; your changes stay in the stash list, S shows them]
```

- "Resolve them" opens the first file: both sides, and the result, where
  `Space` takes a side and `Enter` edits the text
  ([README](../README.md#resolve-conflicts)). After the last file this
  popup is there again, with Continue in place of "Resolve them".
- Or resolve in your editor. Staging (`4`) lists the files in conflict
  first, marked `[U] … conflict`; `Enter` on one opens it, `Space` marks
  it resolved (`git add`).
- While a pull is unfinished every view says so on its status line:
  `Pull of main is unfinished (rebase stopped on a conflict). F: continue
  or abort`. `F` opens the popup again; it fetches nothing then.
- No commit can be made from staging while the rebase or merge is open
  (it would end a merge as an ordinary commit): continue with `F`.
- Abort puts back exactly what was there before the pull: the branch,
  the files, and the uncommitted changes that were stashed for it.
- ghh may be closed in between: the unfinished pull, with the stash that
  belongs to it, is remembered in `.git/ghh/pull.json`.
- Finished or aborted in a shell meanwhile: `F` notices, puts the stash
  back and says how it ended.

### Push

`w` on a local branch pushes it to the branch it tracks; on a branch that
tracks nothing it is a first push to the remote (the only one, else
`origin`) under the same name, and the branch tracks it afterwards. `w` on
a tag pushes the tag.

- The confirm says where it goes and how many commits (`Push topic to
  origin/topic? 1 commit to push.`), or `First push: …`.
- Nothing to push (in step, or only behind): said on the status line,
  nothing asked.
- Not forced. A push git refuses because the remote has commits the
  branch does not build on (the branch is behind, or history was
  rewritten) changes nothing; ghh then asks whether to force-push —
  DANGER, No preselected, with a lease — where the settings allow it
  (not for the main branch and for tags by default):
  [README](../README.md#force-push-after-a-refused-push).
- A push that creates the branch or the tag on the remote can be taken
  back: the status line then ends with `U: undo`, and the undo deletes it
  there again (see [Undo](#undo)). A push to a branch the remote already
  has cannot be undone from ghh. The confirm says so in one line: whether
  the remote has it is known only once git has asked it.

#### A branch that tracks another name

A branch can track a remote branch that is not called as it is:
`git switch -c input-probe origin/main` does it, `branch.autoSetupMerge`
does, and so does "Create it, tracking origin/main, and switch" with the
name changed. A push to "the branch it tracks" would then put the commits
of `input-probe` into `origin/main`, and git does not refuse it. So `w`
asks where to push, with the branch's own name first:

```text
┌ Push input-probe ────────────────────────────────────────────────────┐
│                                                                      │
│  input-probe tracks origin/main: a branch with another name.         │
│  2 commits would go into origin/main.                                │
│                                                                      │
│  > Push as origin/input-probe                                        │
│    Push into origin/main                                             │
│    Cancel                                                            │
│                                                                      │
├──────────────────────────────────────────────────────────────────────┤
│                                                                      │
│  New branch on origin. input-probe tracks it from now.               │
│  U can undo it.                                                      │
│                                                                      │
│  ↑↓ choose   Enter accept   Esc cancel                               │
└──────────────────────────────────────────────────────────────────────┘
```

| Answer | What it does |
|---|---|
| Push as `origin/input-probe` (`Push to …` when the remote has it already) | pushes under the branch's own name, and the branch tracks that one from now. A new branch there: `U` deletes it again and removes the upstream (the old one is set again with `^`) |
| Push into `origin/main` | what `w` did before: the commits go into the branch it tracks. When that is the main branch (the setting `main_branch`, else what the remote calls it, else `main` / `master`) the answer is red and a DANGER question with No preselected follows, listing the commits. `U` cannot undo it |
| Cancel, `Esc` | nothing |

- The first line is yellow. In the list the `Upstream` cell of such a
  branch is yellow too, and so is the upstream in Details.
- The same question for `w` on a commit in the commit list (`Push
  input-probe up to 7c1d2aa`).
- Not asked: the names are equal (also on another remote: `x` tracking
  `fork/x`), a first push, nothing to push.
- A force-push question of such a branch says `… tracks it: a branch
  with another name.`
- Tracking another name on purpose (`work` for `origin/feature`): one
  `↓` more on every push.

#### Push only up to a commit

In the commit list, `w` on a commit (or "Push the branch up to here…" in
the `.` menu) pushes the current branch up to that commit and no further:
ten local commits, the cursor on the fourth, four go and six stay local.

```text
┌ Confirm ──────────────────────────────────────────────┐
│  Push feature to origin/feature up to 7c1d2aa?        │
│  "search: tabs" (Ned Flanders)                        │
│  4 commits go, 6 newer stay local.                    │
│  U can undo it only when it creates the branch there. │
└───────────────────────────────────────────────────────┘
```

- The local branch is not touched; afterwards the `origin/feature` label
  sits on that commit in the list and the status line says how many
  commits are still local.
- A branch that was never pushed: the remote branch is created at that
  commit and the local one tracks it afterwards.
- Refused before anything is asked, with the reason: a detached HEAD, a
  commit that is not on the current branch, a commit the remote already
  has, no remote.
- The remote branch has commits that are not under the selected one: the
  confirm says git will refuse, and it does — nothing changes, and a
  force-push is asked about where the settings allow it.
- The same from a shell: `git push origin 7c1d2aa:refs/heads/feature`.

### Delete on the remote

`X` on a remote branch deletes that branch on its remote. `X` on a local
branch deletes the remote branch it tracks. `X` on a tag deletes the tag
on the remote. What is local stays as it is.

It is a DANGER confirm with No as the default: the branch or tag is gone
for everyone using that remote. `U` can push it back as long as its
commits are still in this repository.

## Undo

`U` takes back the last change made through ghh: a deleted branch comes
back, a rename is reversed, a switch goes back; a squash, an edit of a
commit or a move is taken back (the branch returns to the commit it was
at), a dropped or popped stash returns to the stash list, and changes
discarded in staging (`x`, `X`) are back in their files, as are
untracked files deleted there (`d`, `D`). A commit made
in staging is taken back with its changes staged again, a stash made
there is popped, the changes of an applied stash are taken out of the
files, and a push that created a branch or a tag on the remote is
deleted there. It asks first and says exactly what will happen; pressing
it again takes back the change before. What has no undo, and why, is
listed [below](#what-cannot-be-undone).

The undo list (key `u`, from every view) shows everything that is recorded, newest first, and any line
can be undone on its own, in any order:

```text
│ ghh │ 1 List  2 Branches  3 Tags  4 Staging  5 Stashes  6 Reflog  i Repos  u Undo  o Options  │  Enter: undo the selected change  U: undo the newest  x: forget  X: forget all
┌ Undo (4 of at most 20 kept) ───────────────────────────────────────────────────────────────────────┐
│> 2 min ago   Deleted branch feature/search    can undo: Recreates feature/search at 7c1d2aa.      │
│  10 min ago  Renamed done to finished         can undo: Renames it back to done.                  │
│  14 min ago  Switched to topic                blocked: you are no longer on topic                 │
│  1 h ago     Created tag v1.5                 can undo: Deletes tag v1.5 again.                   │
└────────────────────────────────────────────────────────────────────────────────────────────────────┘
```

| Key | Action |
|---|---|
| `Enter` | undo the selected change, after the confirm; the other lines stay |
| `U` | undo the newest |
| `x` | forget the line without undoing anything (asks, default No) |
| `X` | forget every line without undoing anything (DANGER question, default No); what only an entry kept (discarded changes, the commits of a deleted branch) is then lost |
| `r` | check every line against the repository again |
| `v` | hide / show the Changes pane |
| `Tab` | focus: list / files / changes; `j`/`k`, `PgUp`/`PgDn`, `p`/`P`, `g`/`G` drive the focused one. On the files: pick one to see only its changes |
| mouse | wheel over the changes scrolls them; a click on a file shows only its changes; drag a border to resize, saved on quit (`splits.undo`) |
| `Esc` | changes: back to the list; list: back to the commit list |

Beside the list, the Changes pane shows the files the selected line is
about (on a terminal of 100 columns or more; `v` hides it):

| Line | Changes pane |
|---|---|
| switch that stashed or discarded your changes | those changes — what the undo brings back |
| switch with a clean tree | what differs between the two branches (stat and diff) |
| branch or tag deleted / created, deleted on the remote | the commit it pointed at: header, stat, diff |
| rename, upstream | `No file changes: only the name or the upstream changed.` |
| squash, edit of a commit, move | what differs between the branch before and after the rewrite — often nothing: a squash or a new message changes no file |
| dropped, popped, applied or newly made stash | the changes of the stash |
| commit made in staging | what the commit changed |
| rewrite, fixup or commit on a detached HEAD | what differs between HEAD before and after |
| push that created a branch or tag | the commit it holds on the remote: header, stat, diff |
| changes discarded in staging | the discarded changes: of the discarded files only, what was not staged. Other changed files and what was staged are not shown; the discard left them alone |
| untracked files deleted in staging | the deleted files, each as a new file |

It is read in the background, so moving through the list stays quick. A
commit that is no longer in the repository is said so in the pane.

The Details pane under the list says what the undo of the selected line
will do, before anything is asked:

```text
┌ Details: what undo will do ───────────────────────────────────────────────────────────────────┐
│Deleted branch feature/search    2026-11-26 22:58 (2 min ago)                                  │
│Was at 7c1d2aa "search: tabs" (Ned Flanders), tracking origin/feature/search.                  │
│                                                                                               │
│Undo will:                                                                                     │
│  1. create branch feature/search at 7c1d2aa    git branch feature/search 7c1d2aa              │
│  2. make it track origin/feature/search        git branch --set-upstream-to=origin/feature/…  │
│Not restored: the branch's own reflog.                                                         │
│Can be undone now: Enter (asks first).                                                         │
└───────────────────────────────────────────────────────────────────────────────────────────────┘
```

What was changed and when, the commit it concerns, the steps of the undo
with the git command each one runs, what is not brought back, and whether
it can be undone now.

Mouse: a click selects a line, a second click on it right away is `Enter`
(it opens the confirm), the wheel moves the selection. Text is selected by dragging over it (a double click on text: the word); `Ctrl+C` copies it, a key or the wheel drops it.

`y` copies the line of the change. `.` on the list, or a right click on
a line (which selects it), opens its menu: copy the line, copy the
details, copy the diff (when the entry has one), undo this change, check every entry again, forget this entry,
forget all entries. Every entry is the key written beside it and asks as
that key does. A right click on the Details pane: "Copy details".

A rewrite of history — "Squashed 3 commits on main", "Edited commit
a1b2c3d on main", "Moved a1b2c3d 2 positions down on main" — is undone
by moving the branch back to the commit it was at before (`git reset
--keep`): uncommitted changes stay, and git refuses when they would be
overwritten. It can be undone while the branch is still where the
rewrite left it; with a commit made on top since, the line is blocked
rather than leaving that commit behind. When the rewritten history was
already pushed, the undo is local: the confirm says the remote keeps
the rewritten history, and a push then asks about a force-push. A move
that stopped on a conflict is recorded when the rebase has ended; an
aborted one is not.

On a detached HEAD the same rewrites, a fixup (`m` in staging) and a new
commit are recorded too ("Edited commit a1b2c3d on a detached HEAD"):
the undo moves HEAD itself back, and HEAD stays detached. It can be
undone while HEAD is still detached and on the commit the change left.

A commit made in staging ("Committed a1b2c3d on main") is undone with
`git reset --soft`: the branch is back on the commit before, and what
the commit held is staged again. Not while another commit was made on
top. When the commit was pushed since, the undo is local and the confirm
says that the remote keeps it. The first commit of a repository is not
recorded: there is nothing to go back to.

A dropped stash is put back with `git stash store`: the same stash,
its changes and message, as the newest in the list. A popped stash
(`p` in the Stashes view) is put back the same way; what the pop wrote
into the files stays there.

A stash made in staging (`W`) is undone by popping it: the changes are
in the working tree again, staged again when it was a stash of the
staged changes alone. When git cannot apply it (the files were changed
since) nothing is done and the stash stays.

An applied stash (`a` in the Stashes view) is undone by taking its
changes out of the working tree again: ghh keeps a snapshot of the
uncommitted changes before the apply and one after it. The files of
the stash are written as they were before, their index entries too, and
new files the stash brought are deleted; the stash itself was never
taken out of the list. It is refused once one of those files was
changed again after the apply: the undo would overwrite that.

A push that created the branch or the tag on the remote ("Pushed branch
topic to origin (new there)") is undone by deleting it there again,
after a DANGER confirm, in the background. It is deleted only while the
remote still holds what the push put there (`git push
--force-with-lease=<ref>:<commit> <remote> :<ref>`): when somebody
pushed to it since, nothing is deleted. A branch that tracks it since
that push tracks nothing again. A push to a branch the remote already
had is not recorded.

Changes discarded in staging are written back from a snapshot ghh made
before the discard (`git restore --source=<snapshot> --worktree`): only
the discarded files, as they were, not staged; the index stays. It is
refused while one of those files has unstaged changes again, and while a
merge or a rebase is in progress. A hunk or single lines discarded in the
diff come back the same way; there the file may have other changes, and the
undo is refused once it is not as the discard left it.

Untracked files deleted in staging are written again from the commit
ghh put them into before the delete
(`git restore --source=<snapshot>^3 --worktree`), not staged: the files
by name, never their folder, so a file that came into the folder since
stays as it is. It runs beside the UI, and the line stays in the list
until the files are back. It is refused while one of them exists again. A delete
that ghh did not see the end of (it was killed while the files were
removed) is known by a hidden ref, `refs/ghh/deleting/<commit>`; when
staging opens it is finished and gets its line here. A big delete made with
`delete_untracked_big: "no_undo"` has no line here: it was not kept.

Each line is checked on its own, so an old "Deleted branch" can come back
while newer changes stay as they are. A line that depends on where you
are — a switch — can only be undone while you are still on that branch;
it is shown as blocked, with the reason. The states are read when the
view opens, after every change made in ghh, on `r`, and when the watch
(`watch_secs`) sees that HEAD, a branch, a tag or the working tree
changed outside ghh. A stash made or dropped outside is not seen by the
watch: `r` checks again.

| Action | Undo does | Limits |
|---|---|---|
| Delete local branch | recreates it at the same commit, with what it tracked | the branch's own reflog is gone |
| Rename branch | renames it back | the old name must still be free |
| Create branch | deletes it | not when it moved since, or is checked out |
| Switch | switches back; uncommitted changes go along (the confirm says so) | a change that cannot go there is kept in the stash list, and the status line says so |
| Switch with "stash them" | switches back and applies that stash | on a conflict the stash is kept |
| Switch with "discard" | switches back and restores the discarded changes | untracked files were never touched |
| Set upstream | sets it back | not when it was changed again since |
| Delete tag | recreates it as it was: an annotated tag with its message and tagger | the name must still be free |
| Rename tag | renames it back | the old name must still be free |
| Create tag | deletes it | not when it was moved since |
| Delete on the remote (branch, tag) | pushes it back, after a DANGER confirm, in the background | only while the commits are still in this repository; needs the network; refused when it exists there again; what others did meanwhile is not restored |
| Commit in staging | moves the branch back, the changes staged | not with a commit on top; the first commit of a repository is not recorded |
| Stash made in staging | pops it (staged again for a stash of the staged changes) | not when the stash left the list; git refuses when the files changed since |
| Stash pop | puts the stash back into the list | the files keep what the pop wrote |
| Stash apply | takes the changes out of the files again | refused when a file of the stash was changed since |
| Stash drop | puts the stash back into the list | it comes back as the newest |
| Rewrite, fixup, commit on a detached HEAD | moves HEAD back | only while HEAD is detached and where the change left it |
| Push that created the branch or tag | deletes it on the remote, after a DANGER confirm, in the background | needs the network; refused when the remote moved since |

### What cannot be undone

| Action | Why not | Instead |
|---|---|---|
| Push to a branch the remote already has | taking it back is a force-push over what others may have pulled | a refused push offers the force-push, where the settings allow it |
| Fetch with prune | the pruned remote-tracking refs only mirror the remote | the next fetch shows what is there |
| Stage, unstage (`Space`, `a`, `A`) | the opposite key takes it back at once | `Space`, `A`, `a` |
| Submodule added from a nested repository (`Space`) | `Space` on the staged row takes it back, with its `.gitmodules` change | `Space`, or `A` |
| Abort of a move, a pull, a cherry-pick or a revert | nothing was changed | — |
| A changed setting | it is changed back where it was changed | the Options view (`o`) |
| A forgotten undo entry (`x`, `X`) | forgetting gives the way back up; both ask first | — |
| An undo itself (redo) | not built | do the action again |

```mermaid
flowchart TD
    A[u] --> B{anything recorded?}
    B -- no --> B1[Status: nothing to undo]
    B -- yes --> C[Newest entry]
    C --> D{still safe?<br>name free, ref unmoved,<br>commits present}
    D -- no --> D1[Refused: the status line says which condition;<br>entry stays, nothing changed]
    D -- yes --> E{undo is outward<br>or overwrites?}
    E -- yes --> F[DANGER confirm, default No]
    E -- no --> G[Confirm, default Yes:<br>names the action and what comes back]
    F -- yes --> H[Run the reverse]
    G -- yes --> H
    F -- no --> Z[Nothing changed]
    G -- no --> Z
    H -- ok --> I[Entry removed, lists reloaded<br>Status: Undone ...]
    H -- git refuses --> J[Nothing changed: git's message shown, entry kept]
```

- The conditions are checked against the repository at the moment of the
  undo, not against what ghh remembers.
- The last 20 changes are kept; the setting `undo_keep` (1-200) changes
  that. The commits they need are protected from
  git's garbage collection by hidden refs (`refs/ghh/undo/…`) that are not
  pushed and not listed.
- Where the record is kept is the setting `undo_journal`: `"disk"`
  (default: `.git/ghh/undo.json`, so `U` still works after ghh was closed
  and opened again) or `"session"` (memory only, forgotten on quit, its
  hidden refs removed). See [SETTINGS.md](SETTINGS.md).
- After a change the status line ends with `U: undo`. `U` works in
  every view; `u` opens the list of all recorded changes.
- There is no redo: do the action again.

## Rules that always hold

- Reading never changes the repository: the lists come from
  `git for-each-ref`, nothing is fetched and nothing is written.
- Every change of a ref asks first, with the ref, the commit and what
  would be lost named in the popup. Actions that can lose work or reach
  the remote are DANGER popups with No as the default.
- Before acting, ghh reads the ref again. When it moved or vanished since
  the list was drawn, nothing is done and the list is reloaded.
- Refused, with the reason on the status line: a switch while a rebase,
  merge or cherry-pick is in progress; deleting the checked-out branch; a
  name git does not accept or that is taken.
- A command that needs the network runs in the background and never asks
  for a password behind the screen: a credential prompt becomes an error
  message.

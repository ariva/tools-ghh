# Branches and tags

How ghh lists branches and tags, and how switching, creating, renaming,
deleting and undoing work. The screen is being built in phases; this page
describes the whole design and says for each part whether it is in the
tool today.

| Part | Status |
|---|---|
| Lists, columns, filter, sort, preview, details | built |
| Local branches: switch (local, remote, previous), uncommitted changes, create, rename, delete, upstream | built |
| Undo of those: `U` for the newest, view `0` (`u`) for any of them | built |
| Tags: check out (detached), create, delete, rename, with undo | built |
| From the commit list: branch or tag at the selected commit, refs at a commit | built |
| Lists follow changes made outside; branches of other worktrees marked | built |
| Remote actions: fetch with prune, push, delete on the remote, undo of that delete | built |

A part marked planned is the agreed design, not yet in the tool; where a
section mixes both, the planned bits say so.

- [Looking](#looking): [open](#open-the-screen) · [columns](#columns) · [filter](#filter) · [sort](#sort) · [preview and details](#preview-and-details) · [keys](#keys-today)
- [Changing](#changing): [switch](#switch) · [remote branch](#check-out-a-remote-branch) · [uncommitted changes](#uncommitted-changes) · [create, rename, delete](#create-rename-delete) · [tags](#tags) · [confirmations](#confirmations)
- [Remote](#remote): [fetch](#fetch) · [push](#push) · [delete on the remote](#delete-on-the-remote)
- [Undo](#undo)
- [Rules that always hold](#rules-that-always-hold)

## Looking

### Open the screen

In the commit list press `B` for branches or `T` for tags. It is one
screen with three lists: local branches, remote branches, tags. They are
views `2`, `3` and `4` of the numbered views in the first line of the
screen, so `2`, `3` or `4` opens them from the commit list, from staging
and from the stashes as well.

```text
1 List  2 Local  3 Remote  4 Tags  5 Staging  6 Stashes  0 Undo  │  Enter: switch  -: previous  │  n: branch  t: tag  R: rename  d: delete  …
┌ Local branches (4) · sort: updated ───────────────────────────────────────┐┌ feature/search · last 3 commits ───────────┐
│    Name             Updated          Author         Upstream  Merged      ││+ fd073e6 2026-11-26 22:46 Ned  search: tabs │
│  * main             2026-11-26 22:46 Arunas         =         main        ││+ 924595a 2026-11-26 22:46 Ned  search: OR…  │
│>   feature/search   2026-11-25 23:29 Ned Flanders   ↑1 ↓0     no +2       │└─────────────────────────────────────────────┘
│    fix/null-pointer 2026-11-21 10:39 Summer Smith   -         yes         │┌ Changes [0% - 1/42] ────────────────────────┐
│  - release/0.4      2026-11-20 13:46 Arunas         -         yes         ││commit fd073e6  Ned Flanders  2026-11-26 22:46│
│                                                                           ││search: tabs                                 │
│                                                                           ││ src/search.rs | 12 ++++++---                │
│                                                                           ││+    let tabs = Tabs::new();                 │
└───────────────────────────────────────────────────────────────────────────┘└─────────────────────────────────────────────┘
┌ Details ──────────────────────────────────────────────────────────────────────────────────────────────────────────────────┐
│refs/heads/feature/search  fd073e6   upstream: origin/feature/search (1 to push, 0 to pull)                                │
│Not merged into main: 2 commits only here, 3 behind.                                                                       │
│Last: 2026-11-25 23:29  Ned Flanders  search: tabs                                                                         │
└───────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┘
On main. Previous: release/0.4.
```

### Columns

| Column | Meaning |
|---|---|
| marker | `*` the checked-out branch, `-` the branch that was checked out before it, `w` checked out in another worktree (not switched to or deleted from here; Details names the path) |
| Name | `main`, `origin/main`, `v0.4.0` |
| Updated | date and time of the last commit, local time; for an annotated tag, when it was tagged |
| Author | author of the last commit; for an annotated tag, the tagger |
| Upstream (local) | `=` in step with the branch it tracks, `↑2 ↓1` two to push and one to pull, `gone` the remote branch was deleted, `-` tracks nothing |
| Local (remote) | the local branch that tracks this remote branch, `-` when there is none |
| Kind (tags) | `annot` annotated (own message and tagger), `light` lightweight |
| Merged | `main` this is the main branch, `yes` everything on it is in the main branch, `no +7` seven commits are only here |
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

### Filter

`/` and type. Every word must appear in the name, the author or the last
commit subject; case does not matter. The list narrows with each letter.

```text
┌ Local branches (2 of 14) · filter: search ned · sort: updated ────────────┐
│>   feature/search     2026-11-25 23:29  Ned Flanders   ↑1 ↓0     no +2    │
│    feature/search-ui  2026-11-12 16:02  Ned Flanders   =         yes      │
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

`o` goes through three orders:

| Order | First |
|---|---|
| updated (default) | the ref with the newest commit |
| name | alphabetical |
| recently checked out | the branches you were on last, newest first; the rest by update |

The cursor stays on its ref when the order changes.

### Preview and details

- Right pane: the last 30 commits of the selected ref. This is the ref's
  own history: a branch that is not merged has no rows in the commit
  list, but it has them here. `+` marks a commit that is not in the main
  branch. `Tab` moves the focus there, then `j`/`k`, `p`/`P`, `g`/`G`
  move the cursor: one commit is always selected, the newest at first.
- Under it, the Changes pane: header, stat and diff of the selected
  commit, read in the background. `Tab` once more focuses it and the same
  keys, `PgUp`/`PgDn` among them, scroll it; the mouse wheel over it too. A click on a commit selects it.
- `v` is remembered for each of the three lists on its own — hide the
  panes for local branches and remote branches and tags still show them —
  through every view switch and after a restart (`side_panes` in the
  settings).
- `v` hides both right panes and shows them again; on a terminal narrower
  than 100 columns they are hidden and the list has the whole width.
- Bottom pane: full ref name, commit, what it tracks and how far it is
  from it, whether it is merged, the last commit.

### Keys

| Key | Action |
|---|---|
| `B` / `T` (commit list) | open on local branches / on tags |
| `-`, `U` (in every view) | switch to the previous branch; undo the last branch change |
| `u` | the undo list, view `0` |
| `Enter` | switch to the branch; check out the tag |
| `n`, `t`, `R`, `d`, `^` | new branch, new tag, rename, delete, upstream — see [Changing](#changing) |
| `f`, `w`, `X` | fetch, push, delete on the remote — see [Remote](#remote) |
| `2` `3` `4` | local branches / remote branches / tags |
| `←` `→` | previous / next view, around both ends; a click on a name in the first line goes there |
| `1`, `5`, `6` | commit list / staging / stashes: the numbered views work from every one of them |
| `j`/`k`, `↑`/`↓`, `PgDn`/`PgUp`, `p`/`P`, `g`/`G` | the pane that has the focus: move in the list, select a commit, scroll the changes |
| mouse drag on a border | resize: list / right panes, commits / changes, details; saved on quit (`splits.refs`) |
| `Tab` | focus: list / commits / changes of the selected commit |
| `v` | hide / show the commits and the changes |
| `/` | filter; `Enter` keeps it, `Esc` clears it |
| `o` | sort |
| `y` | copy the name |
| `r` | read the lists again |
| `Esc`, `Backspace` | from the commits or the changes: back to the list; then clears a filter; then back to the commit list |
| `h` / `?` | help |

The first line of the screen names only the keys that act on the list
shown: on remote branches there is no `w`, `R`, `d` or `^` (a remote
branch is not pushed, renamed or deleted locally, and tracks nothing), on
tags no `^`. Pressed there anyway, they say so on the status line.

Mouse: a click selects a ref or focuses a pane, the wheel moves the
selection in the list and scrolls the commits.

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
| `n` | new branch at the selected ref (a branch, a remote branch or a tag): type the name, then "Create" or "Create and switch to it" |
| `R` | rename a local branch, also the checked-out one |
| `d` | delete a local branch |
| `^` | set or change what a local branch tracks; an empty name removes it |
| `X` | delete the branch on the remote — see [Remote](#remote) |

`n`, `R` and `^` open the same popup as above: one line to type and the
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
| `t` | new tag at the selected ref — a branch, a remote branch or another tag. Type the name, then "Create lightweight tag" or "Create annotated tag", which asks for its one-line message next |
| `R` on a tag | rename it: the new name holds the same tag, an annotated one keeps its message |
| `d` on a tag | delete it, after a confirm with No as the default |
| `n` on a tag | a branch at the tagged commit |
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
| Push a branch or a tag | confirm | Yes | where to, how many commits or "first push"; cannot be undone from ghh |
| Delete on the remote (branch, tag) | DANGER confirm | No | gone for everyone using the remote; what is local stays |
| Undo of a delete on the remote | DANGER confirm | No | it is pushed back; needs the network |
| Fetch | none | — | status line: what was updated, new, pruned |
| Delete local tag | confirm | No | tagged commit; a pushed tag stays on the remote |
| Create tag, rename tag | popup with a name to type | first answer | where it points; name taken or invalid |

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
| `w` | push the selected local branch or tag |
| `X` | delete the selected branch or tag on the remote |

### Fetch

`f` asks nothing: it only updates what this repository knows about the
remotes. The status line then says `Fetched: 2 updated, 1 new, 0 pruned.`
The title of the remote list says how fresh it is —
`Remote branches (19) · sort: updated · fetched 3 h ago (f)` — because
that list is only as true as the last fetch.

### Push

`w` on a local branch pushes it to the branch it tracks; on a branch that
tracks nothing it is a first push to the remote (the only one, else
`origin`) under the same name, and the branch tracks it afterwards. `w` on
a tag pushes the tag.

- The confirm says where it goes and how many commits (`Push topic to
  origin/topic? 1 commit to push.`), or `First push: …`.
- Nothing to push (in step, or only behind): said on the status line,
  nothing asked.
- Never forced. A push the remote would refuse (the branch is behind, or
  history was rewritten) fails with git's message and changes nothing.
- A push cannot be undone from ghh; the confirm says so.

#### Push only up to a commit

In the commit list, `w` on a commit (or "Push the branch up to here…" in
the `.` menu) pushes the current branch up to that commit and no further:
ten local commits, the cursor on the fourth, four go and six stay local.

```text
┌ Confirm ──────────────────────────────────────────────┐
│  Push feature to origin/feature up to 7c1d2aa?        │
│  "search: tabs" (Ned Flanders)                        │
│  4 commits go, 6 newer stay local.                    │
│  Cannot be undone from ghh: nothing is ever forced.   │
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
  confirm says git will refuse, and it does — nothing changes.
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
back, a rename is reversed, a switch goes back. It asks first and says
exactly what will happen; pressing it again takes back the change before.

View `0` (key `u`, from every view) shows everything that is recorded, newest first, and any line
can be undone on its own, in any order:

```text
1 List  2 Local  3 Remote  4 Tags  5 Staging  6 Stashes  0 Undo  │  Enter: undo the selected change  U: undo the newest  d: forget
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
| `d` | forget the line without undoing anything (asks, default No) |
| `r` | check every line against the repository again |
| `v` | hide / show the Changes pane |
| `Tab` | focus: list / changes; `j`/`k`, `PgUp`/`PgDn`, `p`/`P`, `g`/`G` drive the focused one |
| mouse | wheel over the changes scrolls them; drag a border to resize, saved on quit (`splits.undo`) |
| `Esc` | changes: back to the list; list: back to the commit list |

Beside the list, the Changes pane shows the files the selected line is
about (on a terminal of 100 columns or more; `v` hides it):

| Line | Changes pane |
|---|---|
| switch that stashed or discarded your changes | those changes — what the undo brings back |
| switch with a clean tree | what differs between the two branches (stat and diff) |
| branch or tag deleted / created, deleted on the remote | the commit it pointed at: header, stat, diff |
| rename, upstream | `No file changes: only the name or the upstream changed.` |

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
(it opens the confirm), the wheel moves the selection.

Each line is checked on its own, so an old "Deleted branch" can come back
while newer changes stay as they are. A line that depends on where you
are — a switch — can only be undone while you are still on that branch;
it is shown as blocked, with the reason. The states are read when the
view opens, after every change made in ghh and on `r`.

| Action | Undo does | Limits |
|---|---|---|
| Delete local branch | recreates it at the same commit, with what it tracked | the branch's own reflog is gone |
| Rename branch | renames it back | the old name must still be free |
| Create branch | deletes it | not when it moved since, or is checked out |
| Switch | switches back | refused while there are uncommitted changes: commit or stash them first |
| Switch with "stash them" | switches back and applies that stash | on a conflict the stash is kept |
| Switch with "discard" | switches back and restores the discarded changes | untracked files were never touched |
| Set upstream | sets it back | not when it was changed again since |
| Delete tag | recreates it as it was: an annotated tag with its message and tagger | the name must still be free |
| Rename tag | renames it back | the old name must still be free |
| Create tag | deletes it | not when it was moved since |
| Delete on the remote (branch, tag) | pushes it back, after a DANGER confirm, in the background | only while the commits are still in this repository; needs the network; refused when it exists there again; what others did meanwhile is not restored |
| Fetch with prune, push | not undoable | push says so before it runs; ghh never force-pushes |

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
- Undo for squash, edit, move and stash drop comes separately, with the
  same key.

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

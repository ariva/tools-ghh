# ghh on Windows, by hand

The tests of the Windows job (`ci.yml`) have no screen. This list is what
a person tries on a real Windows before a release that says "Windows":
in Windows Terminal, with Git for Windows as it installs itself
(`core.autocrlf = true`).

A machine for it: `just windows-vm start`
([crates/ghh/docker/windows](../crates/ghh/docker/windows/README.md)).
`ghh.exe`: the artifact `ghh-windows` of a by-hand run of the job.

Two parts. **A** needs no screen of Windows: ghh runs in the terminal of
the host through `just windows-vm ssh`, which is the same console layer
(ConPTY) Windows Terminal draws from. **B** needs Windows Terminal itself.

Each line: what to do, and what must be seen. A line that fails is fixed
or gets a ticket; its number goes into the notes of the run.

## Before

1. `ghh.exe --version` says the version and the commit of the run. On a
   Windows nothing else was installed on: a program that needs a runtime
   beside it ends there without a word (exit code `C0000135`).
2. `git --version` is there, and `git config --system core.autocrlf` says
   `true`.
3. A repository to work in, on the disk of Windows (not on `Z:`):
   `git clone https://github.com/ariva/tools-ghh C:\work\tools-ghh`, and a
   scratch one made by hand for everything that writes.

## A. Through ssh

| # | Do | Must be seen |
|---|---|---|
| A1 | `ghh.exe C:\work\tools-ghh` | the commit list, drawn whole: borders, colours, no stray letters |
| A2 | `j`, `k`, `PageDown`, `Tab`, `Enter` on a commit, `Esc` | the selection moves, the diff opens and closes |
| A3 | `?` | the help popup; `Esc` closes it |
| A4 | `q` | the terminal is as before: prompt, cursor, no leftover colours |
| A5 | start once, quit, then `dir %APPDATA%\ghh` | `ghh-settings.json`, `ghh-repos.json`, `repos\` |
| A6 | `dir %TEMP%\ghh` | `logs.txt`, written at this start |
| A7 | `i` (Repositories) | the path of the repository without `\\?\`, the home folder as `~` |
| A8 | `i`, `A`, type `C:\wo`, `Tab` | the input starts with the parent folder and `\`; `Tab` completes to `C:\work\` |
| A9 | `ghh.exe "C:\work\with space\repo"` and one in a folder named `ä` | opens, the path is shown right |
| A10 | `!` (shell popup), `dir`, `exit` | a prompt of `cmd.exe` inside the popup, the listing, the popup closes |
| A11 | `set EDITOR=notepad`, a file's menu, "Open in editor" | over ssh: an error on the status line, ghh stays usable (Notepad has no screen there). On the screen (B): Notepad opens, ghh is back after it closes |
| A12 | scratch repository, a file with CRLF, two changes: staging, `Space` on one hunk, `x` on the other, confirm | the file is all CRLF, `git show :file` all LF; `U` brings the discarded hunk back |
| A13 | scratch repository with a merge that conflicts: staging, `Enter` on the file, take one side, edit the other, stage | the file has CRLF and no markers; the merge can be committed |
| A14 | a rebase that stops on a conflict, resolved as in A13, continued | the branch is rebased, `git status` is clean |
| A15 | move a commit, squash two, edit a message; then `u` (undo) | each rewrite does what it says and the undo brings the branch back |
| A16 | two `ghh.exe` on one repository, quit both | both end at once; `.git\ghh\session.json` is there, no `session.lock` left |
| A17 | `o` on a pushed commit | over ssh: the address is copied or shown, no browser is started |

## B. In Windows Terminal

| # | Do | Must be seen |
|---|---|---|
| B1 | A1 to A4 once more | the same, and the colours of the theme |
| B2 | click a commit, a file, a hunk; wheel in the list and in the diff; drag the border between panes | each does what it does on Linux |
| B3 | right click on a commit | the menu, at the mouse |
| B4 | "Copy hash" in the menu, then paste into Notepad | the hash |
| B5 | paste a text with `Ctrl+V` into the search (`/`) | the text, once |
| B6 | `Ctrl+C`, `Ctrl+Left`, `Shift+Tab`, `Alt+Up`, `F12` | each is the key ghh knows it as (help popup); `Ctrl+C` asks or quits, it does not kill the terminal |
| B7 | a commit that changes a picture | the picture as half blocks |
| B8 | `o` on a pushed commit | the page opens in the browser, and ghh says "Opened" |
| B9 | A11 with Notepad | Notepad opens with the file; ghh draws itself again after |
| B10 | make the window very small, then large | ghh follows, nothing is left over |
| B11 | close the window with ghh running, open a new one, start ghh | no process of ghh is left (Task Manager); the session is as it was saved last |

## Not tried here

The old console (`conhost`, `cmd.exe` without Windows Terminal), Windows
on arm64, an `.exe` with a signature.

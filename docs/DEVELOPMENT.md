# Development

## Requirements

- Rust: the version pinned in `rust-toolchain.toml` (rustup installs it
  on first build), edition 2024
- [`just`](https://github.com/casey/just)
- a C compiler (libgit2 is built by `libgit2-sys`). No OpenSSL: `git2`
  is built without `https` and `ssh`, the `git` command does the network
- `git` on `PATH`: the build stamps the commit hash, the tests create
  repositories, and the tool itself calls it

## Recipes

```bash
just                  # list recipes
just check            # clippy (warnings are errors) + tests
just check-bare       # the tests without a terminal, TERM and display, as a build server has them (seconds)
just check-ci         # clippy + tests in a container made like the Linux runner of CI (Docker)
just lint             # clippy only
just test             # tests only
just coverage         # line coverage of the tests, see Tests below
just fmt              # format
just build            # debug build -> target/debug/ghh
just release          # lint, then optimised build -> target/release/ghh
just release-static   # the static Linux binary of a release (musl, in Docker), see Releasing
just run ~/some/repo  # run from source
just install          # cargo install --path crates/ghh --force --locked -> ~/.cargo/bin/ghh

just bench            # synthetic graph-engine and search benches
just bench-repo       # stage costs against the repository in GHH_BENCH_REPO (skips if unset)
just bench-e2e        # release build driven by --auto on that repository, prints --stats

just features         # record the feature pictures and write docs/FEATURES.md (needs Docker)
just demo             # record docs/assets/demo.gif (needs Docker), see below
```

`just --list` shows every recipe with its comment. `build`, `release`,
`run` and `install` pass extra arguments through.

`just check` must pass before a commit.

`bench-repo` and `bench-e2e` take a large repository from the environment:
`GHH_BENCH_REPO=/path/to/big-repo just bench-repo`.

## Layout

```text
Cargo.toml            workspace: members, one version, shared dependency versions
Cargo.lock            committed
rust-toolchain.toml   the pinned Rust version
justfile              recipes
crates/ghh/           the tool: package tool-ghh, binary ghh
crates/ghh/build.rs   version stamp: commit hash and build date
crates/ghh/src/       code; module table in ARCHITECTURE.md
crates/ghh/testing/   sample --auto key scripts
crates/ghh/docker/    Docker images; demo/ records the pictures and the clip: `just features`, `just demo`
docs/                 ARCHITECTURE, DEVELOPMENT, FAQ, SETTINGS, CODING-STYLE
docs/assets/          demo.gif, features/ (the pictures of FEATURES.md), bmc_qr.png
```

[ARCHITECTURE.md](ARCHITECTURE.md) says where code goes and why;
[CODING-STYLE.md](CODING-STYLE.md) says how it is written.

## Tests

All tests are unit tests inside `crates/ghh/src`, at the bottom of the
file they cover.

```bash
just test                               # everything
cargo test -p tool-ghh stash            # tests whose name contains "stash"
cargo test -p tool-ghh -- --nocapture   # with output
```

Tests that need a repository create one in a temp directory and remove
it; none touches the repository you are working in. Tests that need a
screen render into ratatui's test backend, so no terminal is required.
No test reads or writes the clipboard of the machine: under `cfg(test)`
`app/input/clipboard.rs` keeps the copied text per test thread. What you
copied stays yours, and a copy in one test is not seen by another.

`just coverage` prints the covered lines per file and writes
`target/coverage/tarpaulin-report.html`. It needs a current
[cargo-tarpaulin](https://github.com/xd009642/tarpaulin)
(`cargo install cargo-tarpaulin --locked`) and is not part of
`just check`.

Benchmarks are `#[ignore]`d tests run in release mode by the `bench*`
recipes; they are not part of `just check`.

### Driving the real binary

`--auto` feeds keys to the running app, from a comma-separated string
or a script file, and `--auto-delay` slows it down enough to watch:

```bash
just run ~/some/repo --auto "ARROW_DOWN,ARROW_DOWN,ENTER,SLEEP 500,ESC" --auto-delay 200
just run ~/some/repo --auto crates/ghh/testing/keys1.txt --auto-delay 300
```

End with `LOWER_Q` to quit, otherwise the app stays open for manual
use. Add `--stats` for timings on exit and `-y` to skip confirmation
prompts. Key names and the script syntax are in the
[README](../README.md#automation).

This is the only way to check a change end to end. What it still cannot
show: how a particular terminal or font renders the graph, real mouse
behaviour, the clipboard.

### Seeing what the app does

```bash
RUST_LOG=debug just run ~/some/repo --logs /tmp/ghh.log    # terminal 1
tail -f /tmp/ghh.log                                       # terminal 2
```

Inside the app, `F12` (or `Ctrl+J`) opens the same event stream;
`--debug-log <file or pipe>` writes it as the screen shows it, with the time each
thing took. Never debug with
`println!`: it writes over the screen.

## Pictures, the features document and the demo

Three things are produced from the running program, so that they show
the interface as it is:

| Recipe | Writes | From |
|---|---|---|
| `just features` | the pictures in `docs/assets/features/` and `docs/FEATURES.md` | every scene |
| `just features pull staging` | the pictures of those scenes, and the document | the named scenes |
| `just features-doc` | `docs/FEATURES.md` and the table of all features (`crates/ghh/docker/demo/docs/FEATURES-LIST.md`), no recording (seconds) | the features list |
| `just features-kitty` | `image-diff-kitty.png` and `image-diff-blocks.png`: the pictures marked `by_hand`, which the recorder cannot take (no terminal graphics). On the host, in a kitty window; not part of `just features` or `just media` | `crates/ghh/docker/demo/kitty-stills` |
| `just demo` | `docs/assets/demo.gif`, the clip at the top of the README | the scenes marked `in_demo` |
| `just media` | all of it | |

**You changed something a user sees — a screen, a key, a text on it:
run `just features` (and `just demo` when the scene is in the film) and
commit the pictures that changed.** Nothing can check a picture against
the program without recording it, so this is a rule, not a test.

How it is put together:

- `crates/ghh/docker/demo/features.json5` is the list of features: title, keys,
  text, which pictures, which scene, in the film or not. It is the only
  place a feature's text is written; `ghh features` prints it and
  `ghh features --markdown` writes the document from it.
- `crates/ghh/docker/demo/scenes/<id>.tape` is a scene: the keys to
  press, as the body of a [VHS](https://github.com/charmbracelet/vhs)
  tape, with `Screenshot name.png` where a picture is taken. Lines
  `# setup: <command>` run in the repository before ghh starts. A scene
  starts on the commit list and, to be usable in the film, ends there.
  In the film the scenes without setup lines play first, in one ghh
  session; a scene with setup lines comes after them: ghh is quit, its
  lines run where the film does not look, ghh starts again.
- The image (`Dockerfile`) compiles ghh; `record` composes a tape per
  scene (pictures) or one of all the film's scenes; `make-lab` builds
  the made-up repository `shop-api` with its remote and six small
  repositories for the Repositories view, afresh for every scene; `enter` runs the setup lines.
- Recordings repeat exactly: fixed dates in `make-lab`, a stopped
  clock for ghh (`ghh-wrapper`: faketime), durations shown as zero
  (`GHH_DEMO`), a pause after every `Screenshot`. A picture that did not
  change on screen is the same file, byte for byte, so `git status`
  after `just features` lists exactly the pictures that changed.
- `just check` (no Docker needed) fails when `docs/FEATURES.md` or the
  table of all features (`crates/ghh/docker/demo/docs/FEATURES-LIST.md`) is not
  what the list generates, when a picture the list names is missing or
  is taken by no scene, or when a scene takes a picture no feature names.

It needs Docker; the first run takes a few minutes for the Rust build,
a scene about twenty seconds.

## Adding a feature

A feature is one file per layer.

1. `git/<x>.rs`: the repository operation. Takes a `&Path`, returns
   `git::Result<T>`; a new failure is a new `git::Error` variant in
   `git/error.rs`. Re-export it from `git/mod.rs`. Test it against a
   temp repository.
2. `app/models.rs`: a `Mode` variant if it has its own screen or popup;
   a `ConfirmAction` variant if it changes the repository (and add it
   to `is_dangerous` if it destroys something).
3. `app/features/<x>.rs`: state and key handling in an `impl App`
   block. Open with `self.nav.push(Mode::X)`, close with `pop`. Errors
   become `self.status_message`. List the file in `app/features/mod.rs`.
4. `app/input/dispatch.rs`: route the mode's keys to the handler, and
   the key that opens it. Mouse behaviour, if any, in `app/input/mouse.rs`.
   A key that means the same in every numbered view (view switching,
   `U`, `f`, `-`) goes into `App::handle_view_key`
   (`app/features/views.rs`), which each view calls before its own keys:
   never copy it into the views.
5. `app/layout.rs`: the regions, so drawing and hit-testing share them.
6. `ui/screens/<x>.rs` or `ui/popups/<x>.rs`: a `render_*` function,
   called from `ui/renderer.rs`.
7. `app/features/help.rs`: the keys, for the help popup.
8. `events/models.rs`: a `ScreenId` with its name for the debug log.
9. Docs: the README section, a row in [FAQ.md](FAQ.md) (at the end of
   its section; `ghh faq` prints that file and a test checks the
   numbering), a row in the module table of
   [ARCHITECTURE.md](ARCHITECTURE.md). A new settings
   key also goes into [SETTINGS.md](SETTINGS.md).
10. The features list: an entry in `crates/ghh/docker/demo/features.json5`, a
    scene that shows it (a new `scenes/<id>.tape`, or a `Screenshot` in
    one that is there), then `just features`.

`stash` is the smallest complete example: `git/stash.rs`,
`app/features/stash.rs`, `ui/screens/stash.rs`.

## Adding a setting

1. `settings.rs`: the field in `RepoSettings` (an `Option`), a line in
   `overlay` and in `strip_inherited`, the commented entry in
   `EXAMPLE_BODY`.
2. `settings_list.rs`: a row — key, group, label, kind, default, whether
   a change works in the running program, the text. The Options view,
   the reload and the save take it from there.
3. `App::apply_settings` (`app/state.rs`) when the running program keeps
   the value somewhere of its own.
4. `docs/SETTINGS.md`: the row in the fields table. A test fails when
   the list, the example file and the document disagree.

## Pull requests

The title of a pull request is `<type>: <description>`, as a commit
subject is. A pull request is merged as one commit (squash) with the title
as its subject, and the release notes in `CHANGES.md` are sorted by the
type. `.github/workflows/pr-title.yml` fails a pull request whose title
does not fit, and checks again when the title is edited.

| Type | For | Section of the release notes |
|---|---|---|
| `feat` | a new command, key, setting or behaviour | New Features |
| `fix` | a bug fix | Fixes |
| `perf` | the same result, faster or with less memory | Performance |
| `chore`, `build`, `docs`, `refactor`, `test`, `ci`, `style` | everything else | Other |

- `!` after the type marks a breaking change (`feat!: move the debugger
  to Ctrl+J`): a key, setting, flag or file format that no longer works
  as before. It goes to Breaking Changes.
- A scope is allowed and names an area, lower case: `fix(stash): …`.
- One space after the colon, then the description.

The check counts only when it is required: in the settings of the
repository on GitHub, branch protection of `main`, required status check
`pr-title / check`. Squash merging there must take the title of the pull
request as the subject of the commit.

## Releasing

Bump `version` once, in `[workspace.package]` of the root `Cargo.toml`.
`ghh --version` shows it together with the commit hash and build date.

A pushed tag `release-vX.Y.Z` starts `.github/workflows/release.yml`.
Its jobs, each only when the one before passed:

| Job | What |
|---|---|
| `verify` | the tag names the version of `Cargo.toml`, and `CHANGES.md` has the section `## vX.Y.Z`; seconds |
| `check` | lint and tests as `ci.yml` runs them, on Linux and macOS |
| `build` | ghh for Linux (x86_64 and arm64, static: musl) and macOS (Apple silicon and Intel) |
| `publish` | the tarballs with `SHA256SUMS` on the GitHub release of the tag, made as a **pre-release** with the section of `CHANGES.md` as its text |
| `homebrew` | the formula written, checked, pushed to the tap (below) |
| `brew-install` | `brew install` from the tap on macOS (Apple silicon and Intel) and Linux; the binary must say the version and the commit of this run |
| `promote` | the pre-release becomes the latest release, unless a newer one is the latest already (an old run started again) |

The files of a pre-release are public, but `releases/latest`, which
`install.sh` reads, gives the release before it until `promote` ran. So a
run that failed has put nothing in front of the users of `install.sh`: mend
the cause and choose "Re-run failed jobs" (`gh run rerun --failed`), or,
when the fix is a commit, delete the pre-release with its tag
(`gh release delete release-vX.Y.Z --cleanup-tag`) and tag again. One gap
is left: the tap has the new formula before `promote`, because
`brew-install` must read the real tap; when that job fails, users of
Homebrew have the new version already. A release that exists when
`publish` runs (made by hand) is left as it is, pre-release or not.
The failed jobs of an older tag, run again after a newer one is out, move
nothing back: a formula of the tap that is newer is left as it is
(`brew-install` is skipped then), and the newer release stays the latest.

**Release candidates.** A tag `release-vX.Y.Z-rc.N` runs all of it to try a
release, most of all after a change of `release.yml`. The version of
`Cargo.toml` stays `X.Y.Z` (`ghh --version` of a candidate says `X.Y.Z`,
the commit hash tells it apart), and the tag of the release can sit on the
commit of the last candidate. Two differences: the formula is `ghh-rc`
(`brew install ariva/tap/ghh-rc`; it conflicts with `ghh`, both install the
same binary), and there is no `promote`: a candidate stays a pre-release.
A release writes `ghh-rc` too, with its own binaries, so nobody stays on a
candidate. Candidates are removed by hand:
`gh release delete release-vX.Y.Z-rc.N --cleanup-tag`.

`install.sh` reads those files from the latest release
(`crates/ghh/tests/install_script.rs` runs it against a made-up one).

The same workflow then brings the Homebrew formula up to date:
`.github/homebrew/render.sh` fills `.github/homebrew/ghh.rb.tmpl` with the
version and the four sums of `SHA256SUMS` (`render.sh --rc` writes
`ghh-rc`), `brew style` and `brew audit` check it (in a tap made for the
check, which `brew trust` must name first: Homebrew loads no formula of a
tap it does not trust), and it is pushed to
[ariva/homebrew-tap](https://github.com/ariva/homebrew-tap) as
`Formula/ghh.rb` and `Formula/ghh-rc.rb`; `brew install ariva/tap/ghh` is
then run on macOS (Apple silicon and Intel) and on Linux. The push needs
the repository secret `HOMEBREW_TAP_TOKEN`, a fine-grained token that may
write the contents of `ariva/homebrew-tap` and nothing else; without it
the formula is only checked, and the release is promoted all the same. A
formula is tried before a release with a third argument of `render.sh`: a
`file://` folder that holds the tarballs.

Started by hand under Actions, the workflow only builds (no `check`, no
release): the tarballs are artifacts of that run, to try before a tag. `just release-static` builds
the Linux x86_64 one here. That binary uses mimalloc (`main.rs`): with
musl's own allocator a large repository loads half again as slowly.

`.github/workflows/ci.yml` runs what `just check` runs, on Linux, for
every push to `main` and every pull request. A new push to a pull request
stops the run of the push before it. The compiled dependencies are kept
between runs (one cache for a `Cargo.lock` and a compiler; a pull request
reads what `main` wrote).

macOS is not part of that: it takes twice the time of Linux, and a private
repository pays ten Linux minutes for one of macOS. It runs:

- by hand, on any branch: Actions, `ci`, "Run workflow", tick `macos`
  (`gh workflow run ci -f macos=true --ref <branch>`). Each system has
  its box there, `linux` ticked: untick it for macOS or Windows alone
  (`-f linux=false`);
- in every release and release candidate, before anything is built;
- every Sunday (03:00 UTC) on `main`, changes or not: it also shows what a
  new image of the runners broke. A failure is mailed to whoever changed
  the `schedule` of `ci.yml` last. GitHub switches the schedule off after
  60 days without activity in the repository; Actions shows a button then.

A pull request lists the jobs `macos` and `windows` as skipped: they are
there, and did not run.

So a fault that shows on macOS alone is found there, not at the pull
request: start the run by hand for a change that touches paths, temp
folders, the clipboard or the terminal.

Windows is not supported yet. A job for it runs only by hand: Actions,
`ci`, "Run workflow", tick `windows` (`gh workflow run ci -f windows=true
--ref <branch>`). It builds `ghh.exe` (the run's page has it for 7 days
under "Artifacts", `ghh-windows`), then runs the lint and the tests on
`windows-latest`, about 15 minutes. Git for Windows comes with `core.autocrlf = true`:
`.gitattributes` keeps LF in the sources all the same, and the tests read
no git configuration of the machine on any system
(`crates/ghh/src/test_env.rs`). What ghh does in a repository with that
setting, two tests say that switch it on in their own repository
(`with_autocrlf_…` in `git/hunks.rs` and `app/features/conflict.rs`).

Before the job is waited for: `just check-windows` runs the lint for a
Windows target in a container, in seconds. And what no job sees, ghh on
the screen of a real Windows, is the list of
[crates/ghh/docker/windows/TESTING.md](../crates/ghh/docker/windows/TESTING.md), with a Windows for it from
`just windows-vm start`.

It does not run when nothing but documents changed: `docs/`, `README.md`,
`CHANGES.md`, `LICENSE`, the pull request template. `docs/FAQ.md` is the
exception: it is compiled into the binary. One other file in the push is
enough for a full run. Tests read documents too (the headings the features
list links to, `docs/SETTINGS.md`, `docs/FEATURES.md`, the pictures of
`docs/assets/features/`), so a heading renamed or a picture removed in a
push of documents alone turns CI red only at the next change of code: run
`just check` before such a push.

When CI fails and `just check` does not:

- `gh run view --log-failed` shows the step that failed.
- `just check-bare` takes the terminal, `TERM` and the display away, and
  gives the tests a temp folder as macOS has it: long, and behind a link
  (`/var` is `/private/var` there). A test that never calls `set_screen`
  gets 80 x 24 (`app/layout.rs`), never the terminal the tests run in; a
  path that ghh made real is compared with `canonicalize()` of the test's folder.
- `just check-ci` runs lint and tests in `crates/ghh/docker/ci/`: the
  Ubuntu of the runner with the newest git, which is newer than most
  desks have and has refused what older ones took.
- The rest of macOS cannot be imitated on Linux: its file system does not
  tell `A.txt` from `a.txt`, its libc has other signatures. Push the fix
  to a branch, start `ci` there with `macos` (above) and read its run:
  `gh run watch`. `run` of the test
  helpers (`git/refs.rs`) prints what git said, so the log has the reason.

## Troubleshooting

**The terminal is left in a strange state after a crash.** Run `reset`.
The restore guard covers normal exits and signals, not a `kill -9`.

**`ghh --version` says the commit is `unknown`.** The binary was built
outside a git checkout (a source tarball, a packaged crate).

**The graph shows broken or misaligned glyphs.** A font problem, not a
logic one: compare with `--ascii`.

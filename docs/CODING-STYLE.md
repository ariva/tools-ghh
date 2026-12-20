# Coding Style

## Module layout: `mod.rs` is an index, nothing else

`mod.rs` only declares submodules and re-exports. No logic, no types, no
`impl` blocks. Code lives in named sibling files.

```
input/
├── mod.rs        # index only: `pub mod dispatch;` + re-exports
├── dispatch.rs   # key dispatch logic
├── mouse.rs
└── clipboard.rs
```

Good `input/mod.rs`:

```rust
pub mod clipboard;
pub mod dispatch;
pub mod mouse;

pub use dispatch::process_key;
```

Bad: putting the logic itself inside `input/mod.rs`.

Why: `mod.rs` files all share the same filename — a folder full of logic-heavy
`mod.rs` files is painful to navigate in editors and grep output. A named file
(`dispatch.rs`) says what it contains.

## Layers: `git` → `app` → `ui`

- `git/` talks to the repository (libgit2 or the `git` CLI) and knows nothing
  about the TUI. Functions take `&Path` + plain args and return
  `git::Result<T>`.
- `app/` owns state and key handling. One file per feature under
  `app/features/`, each extending `App` with its own `impl App { … }` block.
- `ui/` only draws: `render_*(frame, …, area)` functions reading state they are
  handed. No git calls, no state mutation. It may use `git` *types*
  (`CommitInfo`, `StashEntry`), never `git` functions.
- Popup/screen rectangles are computed in `app/layout.rs` so rendering and mouse
  hit-testing share one source of truth.

Why: a feature is then three predictable files (`git/x.rs`,
`app/features/x.rs`, `ui/screens/x.rs`), and rendering stays testable without
a repository.

## Plain types go in `models.rs`

Shared enums and structs of a module live in its `models.rs` (`app/models.rs`,
`git/models.rs`, `events/models.rs`). State that belongs to a single feature
stays in that feature's file (`SquashMessageState` in `features/squash.rs`).

## Errors: return them, then show them

- Fallible code returns a typed error defined with `thiserror`: one error enum
  per module that can fail (`git::Error`, `automation::Error`),
  plus a `Result<T>` alias, with a
  `#[error("…")]` message per variant and `#[from]` for wrapped sources
  (`git2::Error`, `std::io::Error`). No stringly errors, no hand-written
  `impl Display`/`impl Error`.
- `main.rs` has its own small enum that wraps each layer's error with `#[from]`,
  and prints the message itself before exiting non-zero. No `anyhow`, no
  `Box<dyn Error>`.
- The `app` layer is where errors stop: turn them into
  `self.status_message = Some(format!("Error …: {e}"))`. A failed git
  operation must never crash or silently vanish.
- `unwrap()` is for tests and for invariants proven on the line above. For
  anything touching the repo, the filesystem or user input, use `?`,
  `let … else`, or `unwrap_or`.

## Visibility: as narrow as works

Default to `pub(crate)` (or `pub(super)`) for `App` methods and helpers. Use
`pub` for what a parent `mod.rs` re-exports. Callers import through the
re-export (`crate::git::StashEntry`), not the inner path
(`crate::git::stash::StashEntry`).

## Comments and docs

- Start each file with a `//!` line saying what it is for.
- `///` on public items and on every non-obvious enum variant or struct field —
  say what the value *means* (`/// Stash commit hash — the stable identity.`),
  not what its type is.
- Inline `//` comments explain *why*, especially git quirks
  (`// No --date here: it would turn %gd into a date instead of the index.`).
- Split long files into sections with a banner:
  `// ── App impl: squash mode ────────────────`.

### How a comment is written

Plain words, short sentences, present tense: what a careful colleague
would say across the desk. A comment that is useful stays even when it
could be shorter; a comment is removed only when it is wrong, stale, or
says nothing the line under it does not say.

Patterns to avoid, each with what to write instead:

| Avoid | Why | Instead |
|---|---|---|
| A design argument as one long sentence, clause after clause joined by dashes and "and" | nobody can hold it; the reason gets lost in the telling | one sentence per fact: what it does, then why, then the consequence |
| Project history in the code: who tested it, when, what the code used to do ("the old version froze on…", "seen working by … on 2026-11-27") | it is true once and stale forever; it belongs in the ticket and the commit message | the present state and its reason (`uses only kitty's protocol: the other two are untested`), with the ticket number when the story matters |
| Parameters and return values restated as a bulleted list (`- path: the path`, `Returns: - Option<Guard> — …`) | the signature already says it | only what the signature cannot say: what a `None` means, what the caller must do with the result, which values are refused |
| The same point made two or three times in other words | the reader looks for the difference between the sentences and finds none | say it once, where it applies |
| User-manual text on a function: every key and what it does, as the help popup and the README have it | it goes stale with the next key change, and nothing tests it | the contract of the function (what it handles, what it returns) and where the keys are described (`help.rs`) |
| A comment longer than the code it explains, on code that is not subtle | the length says "this is hard" about something that is not | a shorter comment, or none |

A long comment is right where the code is intricate — a git quirk, an
algorithm, an ordering that matters. Length is not the fault; words that
carry nothing are. A quick test: cross out a sentence, and if the comment
tells the reader the same as before, the sentence goes.

## Tests

- Unit tests sit at the bottom of the file they test, in `#[cfg(test)] mod tests`
  (or a descriptive name such as `cli_tests` when a file has several).
- Test names state the behaviour: `parses_settings_values_case_insensitive`,
  not `test_parse`.
- Benchmarks and anything needing a local repo are `#[ignore]`d and run through
  `just bench*`.

## Colours

- Quiet text (field labels, hints, dividers, the border of a pane without
  focus) is drawn in `ui::helpers::MUTED`, a fixed mid gray. Never
  `Color::DarkGray`: it is the terminal's "bright black", close to black in
  many colour schemes, and what was written in it could hardly be read. A
  test (`no_dark_gray_in_the_ui`) fails when it comes back.
- Something the user must not miss (lines of a message that are not shown,
  an unfinished pull) is not quiet: yellow, or red for what blocks.

## Logging

Never `println!`/`eprintln!` while the TUI is running — it corrupts the screen.
Use `tracing::{debug,info,warn}!` or emit an `AppEvent`; both end up in the log
file and the debug log (`F12`). Neither may carry a password or typed text.

## Tooling

- `just fmt` before committing; default rustfmt, no overrides.
- `just check` (clippy with `-D warnings`, then tests) must pass.
- Fix the lint instead of silencing it. An `#[allow(…)]` needs a reason next to
  it.
- New dependencies go in `[workspace.dependencies]` in the root `Cargo.toml` and
  are referenced with `{ workspace = true }`.

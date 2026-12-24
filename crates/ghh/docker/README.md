# Docker images for ghh

Images for things the host should not do itself. Each subfolder is one
image with its own Dockerfile and a `just` recipe that builds and runs
it; none of them is needed to build or install ghh.

| Folder | What it does | Recipe |
|---|---|---|
| `demo/` | records the feature pictures (`docs/assets/features/`) and the demo clip (`docs/assets/demo.gif`): ghh on a made-up repository, through [VHS](https://github.com/charmbracelet/vhs) | `just features`, `just demo`, `just media` |
| `ci/` | lint and tests as the Linux runner of `.github/workflows/ci.yml` has them: its Ubuntu, the newest git, no terminal, no display; the repository is mounted, not copied. `windows.Dockerfile`: the same with the compiler for a Windows target, for the lint alone | `just check-ci`, `just check-windows` |
| `windows/` | no image of its own: Windows 11 as a virtual machine in a container of [dockur/windows](https://github.com/dockur/windows), to use ghh there by hand. Its [README](windows/README.md) says what it may reach | `just windows-vm` |

The build context is the repository root (`docker build -f
crates/ghh/docker/<image>/Dockerfile .`), so an image can compile ghh
from source in a `rust` stage; `.dockerignore` at the root keeps
`target`, `.git` and `.private` out of it.

## demo/

What is recorded, and which feature each picture belongs to, is not
decided here but in `crates/ghh/docker/demo/features.json5` (see
[docs/DEVELOPMENT.md](../../../docs/DEVELOPMENT.md#pictures-the-features-document-and-the-demo)).
This folder is the machinery.

| File | Role |
|---|---|
| `Dockerfile` | `rust:1-slim-bookworm` (plus `git`, `libssl-dev`, `pkg-config`) builds `ghh --release` with the toolchain `rust-toolchain.toml` pins; `ghcr.io/charmbracelet/vhs` (ttyd, ffmpeg, headless Chrome) gets the binary, `git`, `faketime`, `pngquant`, a `dev` user and this folder as `/opt/demo`; the entrypoint is `record` |
| `features.json5` | the features list: title, keys, text, pictures, scene and `in_demo` of every feature. Compiled into ghh (`ghh features`); `docs/FEATURES.md` is generated from it and the film takes its scenes from it |
| `docs/FEATURES-LIST.md` | generated (`just features-doc`): every feature in one table, its keys, whether the film shows it; each row links to its section of `docs/FEATURES.md` |
| `record` | `record stills [scene…]`: one tape per scene, each on a fresh repository; its `Screenshot` lines become `/out/features/<name>.png`, palette-compressed. `record film scene…`: one tape of the named scenes in one session, `/out/demo.gif`. `/out` is the volume the recipes mount on `docs/assets`; what is written there is handed to the owner of that folder |
| `header.tape` | terminal size, font, theme: the same for every recording |
| `scenes/<id>.tape` | a scene: the body of a VHS tape — keys, `Sleep`s, `Screenshot name.png`. `# setup: <command>` lines run in the repository before ghh starts. In the film a scene with setup lines comes after the scenes without: ghh is quit, the lines run unseen, ghh starts again (`--fresh`). Starts on the commit list; ends there when it is part of the film |
| `enter` | the hidden first command of every tape: builds the repository afresh as `dev` (no settings, no session left from another scene), runs the scene's setup lines, becomes a `dev` shell |
| `make-lab` | builds `~/shop-api` and its remote `~/origin.git`: three merged pull requests, two tags, three plain commits on top that are not pushed, one commit on the remote that is not here (so `main` and `origin/main` have diverged), branches `release/1.1` (merged, pushed), `feature/coupons` (not merged, one commit to push), `origin/feature/search` (remote only), two stashes. Names, code and dates are made up, and the dates are fixed Beside it `~/shop-web`, the repository the scene `repositories` adds and opens, and five small ones (`~/planet-express/*`, `~/garage/*`) that `ghh-wrapper` puts into the list of the Repositories view. People: first and last names of cartoon characters, shuffled |
| `kitty-stills` | not run in the container: `just features-kitty` runs it on the host (kitty, ImageMagick, X11). Takes the pictures marked `by_hand` in the features list, which VHS cannot (xterm.js has no graphics protocol): one changed image — two of the feature pictures, before and after — drawn by kitty itself (`image-diff-kitty.png`) and with half blocks (`image-diff-blocks.png`). Fixed dates, the recorder's colours; the font is the host's, so these two do not repeat byte for byte on another machine |
| `remote-commit` | for setup lines: a colleague's commit on a branch of the remote, through a second clone, with a fixed date |
| `ghh-wrapper` | `ghh` on the PATH in the container: the binary under a stopped clock (faketime) and with `GHH_DEMO` set (durations show as zero) |

Why recordings repeat, byte for byte: every date in the repository is
fixed; ghh runs under a stopped clock, so a commit or a rebase made
while recording gets the same hash each time; durations in status texts
are shown as zero; the cursor does not blink; and a still is taken
with a pause after it (VHS takes it a moment after its line: without
the pause it can show the screen after the next key). A picture that
did not change on screen is the same file after `just features`.

Nothing on screen is real: the repository is built inside the container
for every scene, the user is `dev`, the hostname is `demo-box`
(`--hostname`), and ghh's settings, session and log are the
container's. The keys are typed by VHS into a real terminal, not fed
through `--auto`, so a recording is what a user would see. `.git` is
outside the build context, so `ghh --version` in the image says the
commit is `unknown`; no scene shows it. VHS has no mouse: what only a
click does (the About popup, dragging a border) has no picture.

Row positions in the scenes (`Down 5`, the `Down` in move mode) depend
on the commits `make-lab` creates: change one, check the other.

Iterating on a scene or the repository without a rebuild (the image
already has the binary):

```bash
docker run --rm --hostname demo-box -v "$PWD/docs/assets:/out" \
    -v "$PWD/crates/ghh/docker/demo:/opt/demo:ro" ghh-demo stills pull
```

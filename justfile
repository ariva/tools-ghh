set shell := ["bash", "-cu"]

# list available recipes
default:
    @just --list

# debug build -> target/debug/ghh; extra flags go to cargo
build *args:
    RUSTC_WRAPPER= cargo build -p tool-ghh {{args}}

# lint, then optimised build -> target/release/ghh
release *args:
    just lint
    just build --release {{args}}

# the static Linux binary of a release, as .github/workflows/release.yml builds it -> target/static/x86_64-unknown-linux-musl/release/ghh (Docker; the image is the Rust of rust-toolchain.toml)
release-static:
    docker run --rm -v "$PWD:/src" -v ghh-static-registry:/usr/local/cargo/registry -w /src -e CARGO_TARGET_DIR=/src/target/static rust:1.100 bash -c 'apt-get update -qq && apt-get install -y -qq musl-tools >/dev/null && rustup target add x86_64-unknown-linux-musl && git config --global --add safe.directory /src && cargo build --release --locked -p tool-ghh --target x86_64-unknown-linux-musl; done=$?; chown -R {{`id -u`}}:{{`id -g`}} target/static; exit $done'
    ldd target/static/x86_64-unknown-linux-musl/release/ghh 2>&1 | grep -q "statically linked"

# format the code
fmt:
    RUSTC_WRAPPER= cargo fmt

# clippy, warnings are errors
lint:
    RUSTC_WRAPPER= cargo clippy --workspace --all-targets --all-features -- -D warnings

# unit tests
test:
    RUSTC_WRAPPER= cargo test --workspace

# line coverage of the tests: a table, and target/coverage/tarpaulin-report.html (about 2 min). Needs a current cargo-tarpaulin: `cargo install cargo-tarpaulin --locked`; 0.22 fails with "Parsing failed"
coverage *args:
    RUSTC_WRAPPER= cargo tarpaulin --engine llvm --target-dir target/coverage --out Html --output-dir target/coverage --timeout 400 {{args}}

# lint and tests; `.github/workflows/ci.yml` runs the same two commands
check: lint test

# the tests as a build server runs them (seconds): no terminal, no TERM, no display, and the temp folder long and behind a link, as macOS has it (/var -> /private/var). Finds a test that leans on the desk it was written at
check-bare:
    #!/usr/bin/env bash
    set -eu
    root=$(mktemp -d)
    trap 'rm -rf "$root"' EXIT
    temp=folders/td/609dj45d7gl546wl1mn7dsbh0000gn/T
    mkdir -p "$root/private/var/$temp"
    ln -s private/var "$root/var"
    TMPDIR="$root/var/$temp" setsid -w env -u TERM -u DISPLAY -u WAYLAND_DISPLAY RUSTC_WRAPPER= cargo test --workspace --locked < /dev/null

# lint and tests in a container made like the Linux runner of ci.yml (crates/ghh/docker/ci/: its Ubuntu, the newest git, nothing of this desk) -> target/ci. For a failure of CI that `just check` does not show; macOS cannot be imitated here
check-ci:
    docker build -q -t ghh-ci crates/ghh/docker/ci
    docker run --rm -v "$PWD:/src" -v ghh-ci-rust:/rust -e CARGO_TARGET_DIR=/src/target/ci ghh-ci bash -c 'rustup component add clippy && cargo clippy --workspace --all-targets --all-features --locked -- -D warnings && cargo test --workspace --locked; done=$?; chown -R {{`id -u`}}:{{`id -g`}} target/ci; exit $done'

# clippy for a Windows target, in the container of `check-ci` plus mingw -> target/wincheck. Finds what does not compile on Windows in seconds; the tests need the Windows job of ci.yml (Actions, "Run workflow", tick `windows`)
check-windows:
    docker build -q -t ghh-ci crates/ghh/docker/ci
    docker build -q -t ghh-wincheck -f crates/ghh/docker/ci/windows.Dockerfile crates/ghh/docker/ci
    docker run --rm -v "$PWD:/src" -v ghh-ci-rust:/rust -e CARGO_TARGET_DIR=/src/target/wincheck ghh-wincheck bash -c 'rustup target add x86_64-pc-windows-gnu && rustup component add clippy && cargo clippy --workspace --all-targets --all-features --locked --target x86_64-pc-windows-gnu -- -D warnings; done=$?; chown -R {{`id -u`}}:{{`id -g`}} target/wincheck; exit $done'

# Windows 11 in a container, to use ghh there by hand: `just windows-vm start|stop|remove|ssh` (crates/ghh/docker/windows/README.md; the checklist is WIN_TESTING.md beside it)
windows-vm *args:
    crates/ghh/docker/windows/vm {{args}}

# run the tool from source: just run ~/some/repo
run *args:
    RUSTC_WRAPPER= cargo run -q -p tool-ghh -- {{args}}

# install into ~/.cargo/bin, overwriting any existing binary, deps pinned to Cargo.lock
install *args:
    RUSTC_WRAPPER= cargo install --path crates/ghh --force --locked {{args}}

# Synthetic engine/search benches (machine-independent ceilings).
bench:
    RUSTC_WRAPPER= cargo test --release bench_engines_and_search_synthetic -- --ignored --nocapture

# Stage costs against the large repository named by GHH_BENCH_REPO (skips if unset or absent).
bench-repo:
    RUSTC_WRAPPER= cargo test --release perf_big_repo_stages -- --ignored --nocapture

# End-to-end on the repository named by GHH_BENCH_REPO: load, jump bottom/top, search, filter; prints --stats.
bench-e2e:
    RUSTC_WRAPPER= cargo build --release
    script -qec "./target/release/ghh --path ${GHH_BENCH_REPO:?set it to a large repository} --auto 'SLEEP 6000,SLEEP 200,SLEEP 200,SLEEP 200,UPPER_G,SLEEP 300,LOWER_G,SLASH,LOWER_F,LOWER_I,LOWER_X,ENTER,SLEEP 400,LOWER_Z,SLEEP 300,LOWER_Q' --stats" /tmp/ghh-bench-e2e.log > /dev/null
    @grep -aE "ms=" /tmp/ghh-bench-e2e.log | grep -avE "count=0" | sort -u | tail -30

# Recordings for the documentation (Docker + VHS; crates/ghh/docker/demo/). The image builds the
# binary and a made-up repository; the scenes under scenes/ are the keys that are pressed.
# The list of features, their texts and which scene shows each: crates/ghh/docker/demo/features.json5.

# the feature pictures (docs/assets/features/) and docs/FEATURES.md; `just features pull staging` retakes only those scenes (about 20 s each, a few minutes for all, plus the Rust build)
features *scenes:
    docker build -f crates/ghh/docker/demo/Dockerfile -t ghh-demo .
    docker run --rm --hostname demo-box -v "$PWD/docs/assets:/out" ghh-demo stills {{scenes}}
    just features-doc

# docs/FEATURES.md and the table of all features (crates/ghh/docker/demo/docs/FEATURES-LIST.md) from the features list, no recording (seconds); `just check` fails while they differ
features-doc:
    cargo run -q -p tool-ghh -- features --markdown > docs/FEATURES.md.new
    mv docs/FEATURES.md.new docs/FEATURES.md
    mkdir -p crates/ghh/docker/demo/docs
    cargo run -q -p tool-ghh -- features --list-markdown > crates/ghh/docker/demo/docs/FEATURES-LIST.md.new
    mv crates/ghh/docker/demo/docs/FEATURES-LIST.md.new crates/ghh/docker/demo/docs/FEATURES-LIST.md

# the pictures the recorder cannot take (`by_hand` in the features list): a changed image as kitty draws it and as half blocks. On the host: needs kitty, ImageMagick and an X11 display; a kitty window opens twice for a few seconds
features-kitty:
    RUSTC_WRAPPER= cargo build --release
    crates/ghh/docker/demo/kitty-stills target/release/ghh docs/assets/features

# the demo film docs/assets/demo.gif: the scenes the features list marks `in_demo` — those without `# setup:` lines first, in its order, in one session; then each scene that needs the repository prepared, after a restart of ghh
demo:
    docker build -f crates/ghh/docker/demo/Dockerfile -t ghh-demo .
    docker run --rm --hostname demo-box -v "$PWD/docs/assets:/out" ghh-demo film $(cargo run -q -p tool-ghh -- features --demo-scenes)

# pictures, document and film: after any change of the interface
media: features demo

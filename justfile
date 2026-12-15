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

# everything CI runs
check: lint test

# run the tool from source: just run ~/some/repo
run *args:
    RUSTC_WRAPPER= cargo run -q -p tool-ghh -- {{args}}

# install into ~/.cargo/bin, overwriting any existing binary, deps pinned to Cargo.lock
install *args:
    RUSTC_WRAPPER= cargo install --path crates/ghh --force --locked {{args}}

# Synthetic engine/search benches (machine-independent ceilings).
bench:
    RUSTC_WRAPPER= cargo test --release bench_engines_and_search_synthetic -- --ignored --nocapture

# Stage costs against the big local test repo (skips if absent).
bench-repo:
    RUSTC_WRAPPER= cargo test --release perf_big_repo_stages -- --ignored --nocapture

# End-to-end on the big test repo: load, jump bottom/top, search, filter; prints --stats.
bench-e2e:
    RUSTC_WRAPPER= cargo build --release
    script -qec "./target/release/ghh --path /home/arunas/dev/ariva/repos/big-dummy-repo --auto 'SLEEP 6000,SLEEP 200,SLEEP 200,SLEEP 200,UPPER_G,SLEEP 300,LOWER_G,SLASH,LOWER_F,LOWER_I,LOWER_X,ENTER,SLEEP 400,LOWER_Z,SLEEP 300,LOWER_Q' --stats" /tmp/ghh-bench-e2e.log > /dev/null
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

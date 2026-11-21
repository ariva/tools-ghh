# Recordings for the documentation: a rust stage builds the binary, the VHS
# image (ttyd + ffmpeg + headless Chrome) plays the scenes: `record stills`
# writes the feature pictures, `record film` the demo GIF (`just features`,
# `just demo`). The tape opens a repository that `make-repo` builds inside
# the container, so nothing on screen comes from a real project.
FROM rust:1-slim-bookworm AS build
# libgit2 is compiled by libgit2-sys (C compiler comes with the image) and
# links OpenSSL; git is what build.rs asks for the commit hash (.git is not
# in the build context, so the stamp says "unknown": the demo never shows it)
RUN apt-get update \
    && apt-get install -y --no-install-recommends git libssl-dev pkg-config \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY . .
RUN cargo build --release -p tool-ghh --locked

FROM ghcr.io/charmbracelet/vhs
# faketime: a fixed clock for ghh, so what a scene commits has the same
# date on every run; pngquant: stills as palette PNGs, a third of the size
RUN apt-get update \
    && apt-get install -y --no-install-recommends git libssl3 faketime pngquant \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --create-home --shell /bin/bash dev
COPY --from=build /src/target/release/ghh /usr/local/libexec/ghh
COPY crates/ghh/docker/demo /opt/demo/
# `ghh` on the PATH is the wrapper: fixed clock, GHH_DEMO
RUN ln -s /opt/demo/ghh-wrapper /usr/local/bin/ghh
WORKDIR /out
ENTRYPOINT ["/opt/demo/record"]

# The machine of `.github/workflows/ci.yml`, near enough to fail where it
# fails: the Ubuntu of the runner, the newest git (the runner's comes from
# the same archive), no terminal, no TERM, no display. `just check-ci`.
FROM ubuntu:26.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update -qq \
    && apt-get install -y -qq --no-install-recommends software-properties-common curl ca-certificates build-essential \
    && add-apt-repository -y ppa:git-core/ppa \
    && apt-get update -qq \
    && apt-get install -y -qq --no-install-recommends git \
    && rm -rf /var/lib/apt/lists/*
# rustup only: the toolchain is the one rust-toolchain.toml names, fetched
# on first use into the volume the recipe mounts.
ENV RUSTUP_HOME=/rust/rustup CARGO_HOME=/rust/cargo PATH=/rust/cargo/bin:$PATH
RUN curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none \
    && git config --system --add safe.directory '*'
WORKDIR /src

# The image of `just check-ci` with the compiler for a Windows target:
# `just check-windows` runs clippy with it. Seconds, where the Windows job
# of ci.yml takes a quarter of an hour; it runs no test.
FROM ghh-ci
RUN apt-get update -qq \
    && apt-get install -y -qq --no-install-recommends gcc-mingw-w64-x86-64 g++-mingw-w64-x86-64 \
    && rm -rf /var/lib/apt/lists/*

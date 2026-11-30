# Stats for nerds

What ghh costs: the time to load a history, the memory it takes, the
size of the binary. Measured on four repositories, from 1,735 commits
to the 1.5 million of the Linux kernel.

How the load works is in [ARCHITECTURE.md](ARCHITECTURE.md).

- [How it was measured](#how-it-was-measured)
- [Loading the history](#loading-the-history)
- [The git program alone](#the-git-program-alone)
- [Searching](#searching)
- [The binary](#the-binary)
- [The build](#the-build)
- [History](#history)
- [Not measured](#not-measured)

## How it was measured

- Machine: Intel Xeon W-1290 (10 cores, 20 threads), 128 GB RAM, NVMe
  SSD, Linux. Load average 2 – 3 during the runs. All on 2026-11-29.
- git 2.43.0, Rust 1.100, release build.
- A commit-graph file is present in all four repositories; the disk
  cache holds the repository (a warm start).
- ghh was started with `--fresh --stats` on a pseudo-terminal of
  200 x 60 with a settings folder of its own, and left alone until the
  load was over. Three runs each; a cell is lowest – highest.
- Peak memory is the most the process held at any moment (its maximum
  resident size, `/usr/bin/time`). It counts the pages of the pack
  files a process touched: they are mapped, not copied.

### The repositories

| | small | medium | huge | huge, with a working tree |
|---|---|---|---|---|
| repository | a test repository | a generated repository | the Linux kernel, bare | the Linux kernel, checked out |
| commits from HEAD | 1,735 | 568,506 | 1,509,132 | 1,509,132 |
| `.git` on disk | 3.8 MB | 386 MB | 6.7 GB | 6.7 GB |
| files in the work tree | 42 | 40 | none (bare) | 97,387 (1.9 GB) |

## Loading the history

| Measure | small | medium | huge | huge, with a working tree |
|---|---|---|---|---|
| **whole load**, as the status line says it | 0.01 s | 1.69 – 1.72 s | 5.87 – 5.97 s | 5.84 – 5.91 s |
| first page on screen | 4 ms | 10 – 11 ms | 49 ms | 52 – 61 ms |
| reading all commits (order + reading + rows) | 0.01 s | 1.56 – 1.58 s | 5.60 – 5.70 s | 5.54 – 5.60 s |
| of it: reading the commits and building the rows (estimate: the row above minus `git rev-list`) | 0.01 s | 0.65 – 0.66 s | 2.69 – 2.79 s | 2.62 – 2.78 s |
| putting them into the list, UI thread | 0 – 1 ms | 94 – 106 ms | 252 – 259 ms | 283 – 342 ms |
| **peak memory of ghh** | 23 – 24 MB | 694 – 695 MB | 2.20 – 2.30 GB | 2.49 – 2.52 GB |
| peak memory of `git rev-list`, which runs beside ghh while it loads | 6 MB | 158 MB | 548 MB | 548 MB |

- The first page is on screen within about 50 ms whatever the size:
  you scroll and read while the rest streams in.
- The order of the history comes from `git rev-list` (next table):
  about half of the whole load on the medium and the huge
  repositories.
- The commits are read on up to eight threads.
- Memory is ghh's own rows (about 0.8 kB a commit) and the pages of
  the pack file it touched, roughly half each on linux.
- With a working tree the peak is higher: its 97,387 files are read in
  the background while the history loads.
- `git rev-list` is a process of its own: its memory is on top of
  ghh's while the load runs, and is given back when the load is over.

## The git program alone

What git itself needs on the same repositories, for the part of the
load ghh leaves to it.

| Measure | small | medium | huge | huge, with a working tree |
|---|---|---|---|---|
| `git rev-list --topo-order HEAD` — time | < 0.01 s | 0.90 – 0.94 s | 2.83 – 2.91 s | 2.82 – 2.95 s |
| `git rev-list --topo-order HEAD` — peak memory | 6 MB | 158 MB | 548 MB | 548 MB |
| `git rev-list --count HEAD` — time | < 0.01 s | 0.57 – 0.59 s | 1.80 – 1.87 s | 1.82 – 1.87 s |
| `git status` — time | 1.2 – 1.4 ms | 1.4 – 1.7 ms | — (bare) | 0.10 – 0.12 s |
| `git status` — peak memory | 5 MB | 7 MB | — (bare) | 30 MB |

## Searching

On the huge repository, after the load: every commit of one author,
47,443 matches out of 1,509,132, in 80 ms.

## The binary

The release binary of ghh for Linux x86-64 (`cargo build --release`,
default profile).

| The `ghh` binary | size |
|---|---|
| as built | 12,735,680 bytes (12.15 MB) |
| stripped of its symbols (`strip`) | 9,864,624 bytes (9.41 MB) |
| compressed (`gzip -9`, as a download would be) | 4,656,546 bytes (4.44 MB) |

## The build

| | |
|---|---|
| clean release build | 44.8 s (556 s of CPU) |
| rebuild after a change in one source file | 12.5 s |
| crates in `Cargo.lock` | 343 |

## History

One row a measured version, newest first: the median of three runs on
the small, the medium and the huge (bare) repository. Every change is
against the row under it; `(=)` is no change that can be seen at this
precision. These are runs of their own: a number can be a little off
the ranges above.

Whole load and peak memory of ghh.

| Date | Version | Hash | small load | small memory | medium load | medium memory | huge load | huge memory |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| 2026-11-29 22:18 | 0.4.1 | `225a7dc` | 10 ms (=) | 24 MB (+4 MB, +18%) | 1.72 s (−1.28 s, −43%) | 695 MB (−119 MB, −15%) | 5.99 s (−3.22 s, −35%) | 2.16 GB (+10 MB, +0%) |
| 2026-11-29 22:16 | 0.4.0 | `8330eff` | 10 ms | 20 MB | 3.00 s | 814 MB | 9.21 s | 2.15 GB |

### History of the load time

How long the load took: the whole history, as the status line says it,
and the first page on screen. − is faster.

| Date | Version | Hash | small whole load | small first page | medium whole load | medium first page | huge whole load | huge first page |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| 2026-11-29 22:18 | 0.4.1 | `225a7dc` | 10 ms (=) | 4.1 ms (=) | 1.72 s (−1.28 s, −43%) | 10 ms (=) | 5.99 s (−3.22 s, −35%) | 50 ms (+3.6 ms, +8%) |
| 2026-11-29 22:16 | 0.4.0 | `8330eff` | 10 ms | 4.1 ms | 3.00 s | 10 ms | 9.21 s | 46 ms |

## Not measured

- A cold start (nothing of the repository in the disk cache), a
  spinning disk, a network file system.
- A repository without a commit-graph; a shallow clone; a repository
  with several packs or many loose objects.
- macOS and Windows.
- Searches other than the one above; the small and the medium
  repository for search.

Your numbers will differ; the shape will not.

# Baseline checkpoint, 2026-11-29 UTC

Phase 0 passed. This checkpoint qualifies a reproducible dependency and the
existing regression suites. It adds no Mako-backed SQL behavior.

## Source and environment

- Mako application source: `f5726dcfb5720d55e41345dfd86d84a00fbc9709`.
  The plan commit is `658d27547`; application source was unchanged during
  qualification. Fetches of `origin/mako-dev` at the beginning and end of
  this checkpoint both returned `f5726dcfb`.
- Turso: `a574b02af3fd637a620b62525c6b62250c887654`, unchanged tree
  `5d9a76ddd31be5f0e472250068eb3da2a3671300`. Cargo used `--locked`.
- SQLite oracle: 3.50.4, source ID and checksums in
  [`pin.toml`](../../../dependencies/sqlite-oracle/pin.toml).
- Compiler: Rust 1.97.1, `8bab26f4f 2026-07-14`.
- Container image: `localhost/mako-raft-ci:ubuntu24`, image ID
  `d88fb8afd13e8858bda38b44aa61d483f5e1a6268110bced8f55d6a919caf682`.
  The task container mounts the pinned toolchain at `/opt/task-rust`, this
  worktree at `/workspace`, and isolated build output at `/build`.
- Native host commands use Podman with storage driver `vfs`, root
  `/var/tmp/codex-mako-raft-podman`, and runroot
  `/var/tmp/codex-mako-raft-runroot`. The default Docker alias points to a
  non-writable runroot, so this session uses a worktree-specific container.

## Results

All commands below ran inside the container.

| Check | Command | Result |
| --- | --- | --- |
| Turso core | In `build_sql/turso`: `cargo test --locked -p turso_core --lib` | 1,869 passed, 9 ignored, no failures |
| Turso SQL corpus | `SQL_BUILD_DIR=/build bash ci/sql.sh conformance` | 23,360 passed, 873 skipped, no failures; 98.83 seconds |
| Rocks client contract | `CARGO_TARGET_DIR=/build/mako-target cargo test --locked --manifest-path crates/Cargo.toml -p mako-rocksdb` | 14 tests and 1 compile-fail doctest passed |
| Upper bootstrap | `BUILD_DIR=/build/mako-upper bash ci/upper.sh --bootstrap --cpus 8` | Completed in 76.677 seconds; bootstrap is not a correctness result |
| Upper correctness | `BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8` | Passed in 195.494 seconds, including positive proofs, semantic negative controls and scenarios |
| Source preparation safety | `SQL_BUILD_DIR=/build bash ci/sql.sh prepare-tests` | 6 tests passed, including partial patches, new-file drift and preserving staged edits |
| SQLite oracle | `python3 scripts/sql/build_sqlite_oracle.py --output /build/sqlite-oracle` | Archive and published source hash matched; built binary reports the pinned 3.50.4 source ID |

The SQL corpus comprises `sqlite/conformance/sqlite-sqltests`,
`sqlite/conformance/turso-sqltests` and `testing/shared-sqltests`, with the
Rust backend, eight jobs, snapshot writes disabled and the upstream guide's
`--snapshot-filter __never__`. The reported skips are not passing tests.
Ignored core tests retain their upstream status. No exclusions were removed
or weakened. Upstream compiler warnings are recorded in the build logs.

Raw logs remain under host path `/var/tmp/mako-turso-sql-build`, mounted at
`/build` in the task container. [baseline-logs.sha256](baseline-logs.sha256)
records their relative paths and checksums. The upper report also records
source hashes, dependencies, proof results and timings.

## Next checkpoint

Begin phase 1 with the required `CursorTrait::get_pager` dependency. Allow a
logical cursor to operate without a pager, preserve the native cursor path,
and reject pager-only operations explicitly. Then introduce the session,
catalog and transaction backend contract identified in the
[storage inventory](storage-boundary.md). A cursor-only patch does not finish
phase 1; ordinary SQL must reach an instrumented model backend before its exit.

The [compatibility inventory](compatibility.md) contains 779 upstream feature
entries. Every Mako entry remains unqualified. The unmodified native backend's
passing tests do not establish Mako SQL support.

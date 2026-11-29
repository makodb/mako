# Shared KV runtime ownership

Phase 2a is complete. `mako-kv::runtime::RuntimeBackend` owns the existing
coordinator lanes, node owner thread, owned command/reply channels, attempt
identity, pending-outcome fences and resolution path. This moves the production
implementation out of the Rocks facade without changing its OCC or durable
commit protocol.

`mako-rocksdb` retains file adoption, opening options, column-family handles,
write-option checks and its existing custom Backend entry point. Its new
`DB::from_runtime_backend` attaches to an `Arc<RuntimeBackend>`. Several facade
handles and KV sessions therefore share one node and one coordinator pool.
A live session keeps that runtime alive after the API handles are dropped.

The generic constructor accepts raw KV tables without a Rocks `default` column
family. The Rocks constructor validates that requirement after manager config
resolution and before opening files or listeners. Common durability, raw-table
and complete-routing checks remain in the shared constructor.

The default KV package still builds no physical engine, RPC or SQL frontend.
The `rocksdb-engine` and `masstree-engine` features enable the concrete runtime.
The existing lost-commit-reply test uses an explicit dependency test-hook
feature, which is absent from the normal production dependency graph.

## Qualification

The unchanged native baseline at `fa4c190d5` passed 40 fresh-process cases before
the implementation moved. After extraction, all 43 cases passed: the original
40 plus shared ownership/conflicts, a generic schema without a default column
family, and validation before storage startup. The ownership case drops every
API handle while a KV session remains active, commits through that session,
then reopens storage and checks the committed value.

| Gate | Result |
| --- | --- |
| Rocks/KV fresh-process suite | 43 passed, no failures |
| Optional Masstree integration | 6 passed, including mixed-engine transactions, adoption, Raft and crash recovery |
| Bounded upper gate | All 70 stages passed in 229.272 seconds; 300-second limit unchanged |
| Upper executable tests | 179 distributed STO, 16 workspace and 29 sharding cases passed |
| Production Rocks-only audit | Dependency and symbol checks passed for all 8 executables |
| Native source audit | 16 reviewed storage sources; no application or generated C++ |
| Formatting and component inventory | Passed |

The upper adapter audit follows the transaction calls into the new KV file and
also checks the facade's forwarding calls. No correspondence check or semantic
negative control was removed. All 307 input fingerprints still match the checked
source. The report is
`/var/tmp/mako-turso-sql-build/mako-upper/upper/runs/20261129T060004-rq358_x5/report.json`.
Checksums of that run and the native logs are in
[mako-kv-runtime-logs.sha256](mako-kv-runtime-logs.sha256).

## Reproduction and retained setup failures

Commands ran in the worktree's build container with Rust 1.97.1. Build the
manager fixture before running the Rocks integration suite:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8
cargo build --locked --manifest-path crates/Cargo.toml -p mako-runtime \
  --features logging,rocksdb-engine --bin mako_manager
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-rocksdb --features mako-rocksdb/native-fixtures
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
```

The production audit used the same build commands as `RocksdbRuntime.cmake`,
then `scripts/audit_rocks_runtime.py` with `--target-dir /build/mako-target`
and `--profile debug`. Its output is `/build/logs/mako-kv-runtime-audit-01.json`.

Optional Masstree tests used the `MASSTREE_TX` CMake profile, Clang 22/libc++,
and its audited native archive. The existing pinned `third-party/rusty-cpp`
submodule supplies ownership headers at `7e0c201f1b0d548f0166dc9ee700f24bc18066a4`.
No code generation was run. Native Cargo linking used the CMake integration
variables `MAKO_MTREE_NATIVE_INTEGRATION`, `MAKO_MTREE_NATIVE_LIB_DIRS` and
`MAKO_MTREE_NATIVE_LIBS`. The fresh-process runner selected all six existing
Masstree cases with `mako-rocksdb/native-fixtures,mako-rocksdb/masstree-engine`.

The retained first baseline attempts record a missing worktree path alias and
an unbuilt manager executable. Both were container setup issues. The first
optional Masstree attempts record missing native link settings and uninitialized
ownership headers. The successful retries used the same implementation source;
no tests or assertions were weakened.

## Next checkpoint

This extraction does not establish opaque reads. The client still records OCC
dependencies and validates at commit. SQL cannot expose those unchecked reads.
Phase 2b adds read histories for points, absence, ranges, later scan pages and
multiple participants, then implements and qualifies the required read model.

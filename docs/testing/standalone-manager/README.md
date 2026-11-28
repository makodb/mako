# Standalone manager qualification

Qualified on 2026-11-28 UTC in `/var/tmp/mako-shard-rust`, based on
`6e1e2d73ae4286266c53f1b6aee6332ef0eac271` plus the standalone-manager changes.
All compilation, tests and proofs ran in the pinned development container.
No performance benchmark was run.

## Results

| Check | Result |
|---|---|
| Upper protocol scenarios, Verus proofs and semantic negative controls | Passed in 158.080 seconds on 32 CPUs, within the unchanged 300-second budget |
| Native runtime, RocksDB facade and workload cases | 147 distinct cases passed in fresh processes |
| Strict Clippy | Passed for runtime, facade and workloads, all targets, both engines and test hooks |
| CMake profiles | NATIVE_RUST and ROCKSDB_RUNTIME configured; dedicated native manager and all RocksDB production programs built |
| Manager isolation | No Masstree dependency or symbol; dedicated manager target did not build the native storage archive |
| RocksDB production audit | Eight binaries passed graph, symbol and native RocksDB linkage checks |
| Component boundaries | Workload and STO checks, three workload negative controls, three census tests and four Masstree component tests passed |
| Final source correspondence | Sharding source coverage and trusted-adapter mapping audits passed |
| Launcher with Masstree | Two shards, two workers, 20 committed transactions, all children joined |
| Launcher with direct RocksDB | Two shards, two workers; 20 commits, then reopen and another 20; durable counter advanced 0 → 20 → 40 |
| Launcher TPC-C smoke | Two shards with direct RocksDB, 20 attempts per worker, both shards committed and all children joined |

The process cases include manager outage while data reads/writes continue;
local manager restart/checkpoint; a partitioned manager leader; failover after a
saved migration Commit; whole-manager-group restart from checkpoint; and
existing local/replicated migration crash boundaries with both data engines.
The embedded API case opens ordinary upstream RocksDB files through
`DB::open_shard`, survives manager outage/restart, and checks rows with upstream
RocksDB afterward. Metadata tests cover stale writer rejection, checkpoint
identity/corruption rejection and a checkpoint larger than one RPC payload.

The full native run passed 118 cases before finding an old CLI fixture that
still addressed shard zero. After updating it to address the manager and pass
the cluster name, a focused run completed the remaining targets and repeated
the affected manager/process cases. Their union is the 147 cases in
[native-cases.json](native-cases.json). Assertions and deadlines were preserved.

Earlier diagnostics also caught a process-local retry counter left in the new
manager process, an ephemeral listener collision, and missing single-data-shard
manager handling. These were corrected and the affected cases passed. The
counter now records the actual destination range-lock wait. Review also removed
the RPC size cap from accumulated checkpoints and the leader-readiness timeout
from standby manager replicas. The manager/process cases and strict Clippy were
rerun after the replica startup change. The proof inputs did not change after
the reported upper run apart from ownership documentation in `host.rs`; final
source correspondence audits passed afterward.

## Reproduction

Use the native linkage environment documented in the development guide, inside
the container, then run:

```sh
python3 scripts/upper_check.py --cpus 32
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-runtime --package mako-rocksdb --package mako-workloads \
  --features mako-runtime/replication,mako-runtime/rocksdb-engine,mako-runtime/test-hooks,mako-rocksdb/masstree-engine,mako-rocksdb/native-fixtures,mako-workloads/replication,mako-workloads/rocksdb-engine
cargo clippy --locked --manifest-path crates/Cargo.toml \
  -p mako-runtime -p mako-rocksdb -p mako-workloads --all-targets \
  --features mako-runtime/replication,mako-runtime/rocksdb-engine,mako-runtime/test-hooks,mako-rocksdb/masstree-engine,mako-rocksdb/native-fixtures,mako-workloads/replication,mako-workloads/rocksdb-engine -- -D warnings
```

Build `mako_manager` from NATIVE_RUST without building a storage target. The
ROCKSDB_RUNTIME `mako_runtime` target builds all production programs and the
RocksDB API example. Use `examples/run_native.py` with `--count 10` for transaction
smokes and `--count 20 --seconds 30` for the TPC-C smoke. Pass a retained
`--data-dir` with `--create` on the first transaction run, then reopen without
`--create`. The launcher retains its explicit manager and shard endpoints.

Evidence: [upper report](upper-report.json), [manager isolation audit](manager-audit.json),
[RocksDB audit](rocks-runtime-audit.json), and [successful and failed diagnostic logs](logs.tar.gz).
The logs include the exact 118-case run, the 36-case completion run with seven
repeated cases, the final Clippy invocation, build audits and launcher results.

This revision uses bootstrap-configured membership, schema and endpoints.
Live membership changes and automatic balancing remain outside its scope.

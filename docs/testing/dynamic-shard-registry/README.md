# Dynamic shard registry qualification

Qualified on 2026-11-28 UTC in `/var/tmp/mako-shard-rust`, based on
`6e1e2d73ae4286266c53f1b6aee6332ef0eac271` plus the standalone manager and
registry changes. All compilation, tests and proofs ran in the configured
build container. No performance benchmark was run.

| Check | Result |
|---|---|
| Upper scenarios, same-source Verus proofs and semantic controls | Passed in 162.547 seconds on 32 CPUs, within the unchanged 300-second deadline |
| Full runtime, RocksDB API and workload regression | 156 cases passed in fresh processes |
| Final affected regression cases | 76 cases passed after sharing the RPC transport and extending warehouse-growth coverage |
| Strict Clippy | Passed for runtime, API and workloads, all targets, both row engines and test hooks |
| Dedicated manager build | Passed without a Masstree dependency, symbol or native storage archive |
| RocksDB-only production build | Eight binaries passed dependency, symbol and native RocksDB linkage audits |
| Component census and source correspondence | Current; final upper input hashes match the qualified sources |

The process tests grow a bootstrap-one deployment without restarting its
original gateway, activate a new logical ID, migrate raw and warehouse ranges,
drain shard zero, refuse removal while it still owns ranges, and retire it.
Manager restart/checkpoint retains registry versions, nonces and tombstones.
The removed host reopens for recovery without regaining admission. The embedded
API test opens new members beyond the bootstrap count and exercises a Draining
shard as a participant of an Active coordinator. CLI tests cover inspection,
registration, cancellation of a never-active host, and identity non-reuse.

Failure coverage includes manager Raft failover and checkpoint recovery,
registration of a new three-replica data group, and data-leader loss while the
manager is offline. The new leader must refresh membership before admission.
Prepared removal keeps the vote and protection intact; a different empty shard
can retire while that prepared shard remains blocked. Recording and completing
Commit permits the first removal, with historical completion still available.
Unit cases cover version conflicts, permanent endpoint identity, worker capacity,
admission cuts and independent metadata/registry revisions.

The upper gate checks the production lifecycle decisions without SRPC, Raft,
RocksDB or Masstree. Four additional semantic mutants must fail verification:
ignoring pending participants, admitting new coordinators while Draining,
removing owned ranges, and accepting conflicting equal-version publications.
Adapter concurrency, persistence and network effects remain trusted by those
proofs and have separate concrete tests. The full regression includes existing
OCC+2PC, migration crash boundaries, engine switching and Rust TPC-C cases.

An older cold-start fixture needed a valid manager connection so its deliberate
failure still occurred after weak callback registration. Its original Closed
assertion remains. Early development checks also distinguished gateway proxying
from local coordination; direct embedded-API and admission tests enforce the
Joining/Draining restrictions. The archived diagnostics retain these failed
runs as well as the successful qualification.

## Reproduction

Use the native linkage environment in the development guide, inside the build
container:

```sh
python3 scripts/upper_check.py --cpus 32
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-runtime --package mako-rocksdb --package mako-workloads \
  --features mako-runtime/replication,mako-runtime/rocksdb-engine,mako-runtime/test-hooks,mako-rocksdb/masstree-engine,mako-rocksdb/native-fixtures,mako-workloads/replication,mako-workloads/rocksdb-engine
cargo clippy --locked --manifest-path crates/Cargo.toml \
  -p mako-runtime -p mako-rocksdb -p mako-workloads --all-targets \
  --features mako-runtime/replication,mako-runtime/rocksdb-engine,mako-runtime/test-hooks,mako-rocksdb/masstree-engine,mako-rocksdb/native-fixtures,mako-workloads/replication,mako-workloads/rocksdb-engine -- -D warnings
```

The final focused runner selects `--lib --test manager --test participant
--test migration --test native` for runtime and API packages, with both engines,
logging and test hooks. Build the dedicated `mako_manager` target in NATIVE_RUST;
build `mako_runtime` in ROCKSDB_RUNTIME and run `scripts/audit_rocks_runtime.py`.
Do not run the native cases together in one test process.

Evidence: [case list](native-cases.json), [upper report](upper-report.json),
[manager isolation](manager-audit.json), [RocksDB build audit](rocks-runtime-audit.json),
and [logs](logs.tar.gz).

Each shard's Raft group remains fixed. Automatic placement, catalog expansion,
reference-table equality checks and removal of historical recovery files are
outside this feature. The book documents the lifetime ID/worker capacity and
these operational contracts.

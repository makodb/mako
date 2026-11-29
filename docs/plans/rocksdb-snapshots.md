# Read-only RocksDB-shaped snapshots

Use the existing HLC format and the agreed relaxed boundary. Each read selects
the newest available committed version at or below the handle's timestamp.
Updates and tombstones retain earlier versions. Late commits may change a later
read at the same timestamp. No closed timestamp or cross-shard atomic snapshot
is promised. Snapshot reads cannot join a read/write transaction.

- [x] Retain committed versions in RocksDB metadata, atomically with current rows,
      tombstones and the applied log prefix. Preserve native user-row bytes.
- [x] Expose bounded historical reads through the shared application/log contract.
      Flush committed Masstree materialization before these reads so both modes
      share one durable history implementation.
- [x] Route historical point reads and scans through the transaction runtime,
      including authority and migration protection. Reject snapshots after a
      routing generation change because migration currently transfers latest rows.
- [x] Add `snapshot()`, `SnapshotWithThreadMode`, snapshot gets/multi-gets/iterators
      and `ReadOptions::set_snapshot`. Include raw iterator traversal used by
      mako-cloud. Keep snapshot creation infallible in shape, deferring admission
      errors to reads. Validate database ownership and reject transactional mixing.
- [x] Test the facade without native engines; test durable history separately;
      run native API tests for both modes, restart, scans and routing refusal.
      Update the book and component accounting with evidence.

Version garbage collection is deferred. This version retains history on disk
indefinitely, including across checkpoints and engine switches. Snapshot handles
are database-bound, cannot be reopened on another handle, and do not hold a
transaction lane or migration lock between reads. Existing iterator capacity
limits remain explicit errors.

Build/test/proof commands run in the configured container with immutable source
for the duration. Native cases use fresh processes. Performance tests remain
outside the development gate.

Completed with 17 engine-free facade cases, 29 isolated RocksDB cases, 35 native
API cases and 20 native runtime cases. Final boundary checks and strict Clippy
passed. The 32-CPU upper gate passed 226 scenarios, 1,609 verification checks
and 35 semantic negative controls in 165.784 seconds. See the
[qualification record](../testing/rocksdb-snapshots/README.md). Historical read
selection is tested Rust code; this work adds no claim of a Verus proof of MVCC
storage or timestamp closure. No performance benchmark was run.

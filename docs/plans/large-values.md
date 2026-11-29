# Larger native values

Support 16 MiB user values in both data engines, preserving ordinary RocksDB
column-family keys and value bytes. Durable prepare records have a separate
32 MiB encoded limit. Transport and storage envelopes get explicit headroom.
No chunk keys, alternate user-row format, or change to OCC/2PC decisions.

## Work

- [x] Define shared row/transaction limits and align API/adoption validation.
- [x] Align LocalLog, ReplicatedLog, materialization and bootstrap bounds.
- [x] Make routed scans and migration advance with a maximum-size row while
      bounding collected page bytes and avoiding oversized lookahead batches.
- [x] Bound queued payload bytes and reject over-budget work before effects.
- [x] Add isolated boundary/atomicity tests and separate native lifecycle tests
      for adoption, both engines, local/Raft restart, replication and migration.
- [x] Run component checks and the engine-free upper proof/scenario gate inside
      the build container. Update book, inventory and recorded evidence.

Keep manager registry/configuration/control limits independent of larger data
messages. Performance benchmarks remain outside the development gate. Native
tests use the fresh-process runner. No source or documentation edits while a
build, test or proof command is running.

## Qualification

Completed on 2026-11-28 in the configured build container. The engine-free upper
gate passed 224 executable scenarios, 1,609 Verus checks and 35 semantic negative
controls in 162.406 seconds on 32 CPUs. Native API tests passed all 33 cases,
including seven larger-value lifecycle cases. Separate RocksDB, Masstree,
runtime and Raft suites passed 26, 48, 20 and 40 cases respectively. The SRPC
byte-budget test and strict Clippy checks passed.

Bulk migration needed a separate durable-I/O deadline. A Raft membership test
timed out while storage tests competed for I/O, then passed both alone and in
the complete Raft rerun with its original assertions and deadline. These runs
and their limits are recorded in the [qualification](../testing/large-values/README.md).
Performance benchmarks and sanitizer suites were not run for this change.

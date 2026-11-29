# One HLC format for transaction timestamps

Replace the distributed `u32` timestamp and decimal epoch packing with the
existing 16-byte `MakoTimestamp`: big-endian physical microseconds, logical
counter and allocator origin. Keep epochs as separate metadata. Raft positions,
OCC counters and routing generations retain their own types.

## Work

- [x] Define canonical HLC allocation, observation, serialization and explicit
      commit-time/epoch metadata. Test rollback of physical time, logical carry,
      concurrency, recovery floors and exhaustion.
- [x] Carry complete HLC timestamps through STO, participant contracts, OCC+2PC,
      RPC, journal records, scans and migration. Remove the unused old redo reader.
- [x] Update direct RocksDB and native Masstree storage, retained histories,
      checkpoint/replay and ABI contracts. Preserve native user-row bytes and
      ordinary RocksDB adoption. Reject old Mako metadata instead of converting it.
- [x] Update isolated tests and proof contracts, then run storage and runtime
      integration checks separately in the build container.
- [x] Update the book, component accounting and qualification evidence.

Distributed coordinators bind timestamp origins to their permanent logical shard
identity. Every allocator advances beyond observed dependencies and recovered
commit timestamps. A timestamp remains an ordering boundary, not evidence that
every earlier transaction has completed.

This change supplies the clock for the proposed relaxed multiversion reads.
The public RocksDB-shaped snapshot API and its version-retention lifetime are
separate work; this change does not claim a stable distributed snapshot.

Run native cases in fresh processes and keep Raft timing tests separate from
heavy storage workloads. Do not edit source or documentation while a build,
test or proof is running.

## Qualification

Completed in the configured build container. The upper gate passed in 172.436
seconds on 32 CPUs, with 223 scenarios, 1,609 verification checks and 35 negative
controls. Core/model/datatype tests passed 452 cases including doctests. Native
component, isolated RocksDB, runtime and API suites passed 50, 27, 79 and 33 cases.
UBSan passed all 48 Masstree adapter cases. Strict Clippy and component/native
source audits passed. See [recorded evidence](../testing/unified-hlc/README.md).

The native row initializer needed explicit aggregate braces after the metadata
widening; the unchanged history oracle caught the error before qualification.
RocksDB now declares its distributed STO feature explicitly so its isolated
component build does not rely on runtime feature unification. No performance
benchmarks, ASan or TSan campaigns were run.

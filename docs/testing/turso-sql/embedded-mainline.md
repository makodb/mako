# Embedded replica controls and SQL integration

Mainline `8fbd6501385c17e5cdbff9dd568dbb2bd5877a2a` adds embedded Raft status,
quorum-authority checks and membership changes. The SQL branch carries those
controls through `mako-kv::RuntimeBackend`, which already owns the node used by
both APIs. The Rocks facade reexports the shared configuration and status types
and retains its own bounded polling watch. SQL does not depend on the facade.

The shared runtime validates the permanent replica directory before opening
native resources. It checks local listeners, group identity, bootstrap voter
addresses and complete transaction routing. Existing constructors remain
available without a directory. The facade still rejects embedded replication
options for manager-owned shards and preserves raw table ownership.

The full facade qualification exposed an earlier Masstree budget regression.
Exact missing-key validation retains a predicate alongside the row and
insertion metadata. A 10,000-key atomic batch exceeded the old 20,000-item cap.
The runtime adapter now permits 60,000 bookkeeping items while retaining the
20,000 row-lock limit. The existing large-batch and bidirectional paging test
passes without changing its input or splitting its transaction.

The first broad run also selected a cached `mako_manager` built for the previous
wire version. The qualification command now builds and explicitly selects the
current helper before cross-package migration tests. The earlier logs, binary
identity and failing database directories remain in the artifact record.

The merged source passes 65 fresh-process facade cases, including both embedded
replication cases. The engine-free package checks pass 62 tests and one
compile-fail doctest, and the native shared-KV unit checks pass seven cases.
Each storage engine passes nine focused KV histories and six SQL histories.
Strict Clippy checks pass for the runtime, shared KV package and facade.

Qualification uses implementation tree
`bf958c57619efb3957196ecc103080ccb4c0bef6` over `626de83f7`, merging mainline
`8fbd65013`. The [artifact manifest](embedded-mainline-logs.sha256) records 31
files under `/var/tmp/mako-turso-sql-build`, including source inputs, commands,
logs and failed-fixture hashes. Frozen source hashes remained unchanged during
the final passing run.

The two embedded replica tests exercise real process election, lost quorum,
restart, outcome resolution and voter replacement. They do not establish Raft
failover correctness for the new SQL connection leases. The full SQL/CLI corpus,
upper proof gate and sanitizer campaigns were not repeated for this integration.
Turso's patched source is unchanged. Connection exclusion and runtime journal
policy transitions remain the next SQL implementation step.

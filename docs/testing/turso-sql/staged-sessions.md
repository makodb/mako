# Staged effects and savepoints

`mako-kv::staged::StagedSession` owns one captured Mako read view. Private puts
and deletes stay in its ordered buffer until commit. A nested undo log restores
prior values, tombstones and absence from the private buffer. Rollback-to keeps
the named mark and removes younger marks; release removes the named mark and
younger marks. Released inner work remains subject to an outer rollback.
Read dependencies remain in the original native attempt.

The first private write checks whether the retained view is current. A stale
result returns Busy and leaves the reader usable. Accepted writes read their
original point or absence before entering the buffer, so routing, table
validation and read dependencies still go through the shared native session.
The write generation advances on attempted mutations and rollback. Marks include
the transaction identity and a never-reused local sequence.

Scans merge buffered effects with retained rows in byte order, including reverse
traversal and binary prefix keys. Deletes do not consume the row limit. The
implementation uses one native row of lookahead and refuses a collection above
32 MiB. It does not yet provide a continuation token or efficient batched reads.
Those are the next checkpoint, not an implied capability of this scan helper.

Limits bound distinct private keys, undo entries, mark depth and charged bytes.
Byte charges include keys, values and fixed entry metadata, rather than claiming
exact allocator accounting. Each rejected mutation leaves private contents and
marks unchanged. Rollback and release reclaim undo charges. Native commit still
checks the separate encoded prepare-record limit. Large SQL transactions remain
compatibility work; the buffer never splits one transaction into visible pieces.

Commit flushes the surviving mutations once into the original native attempt,
then invokes its existing atomic commit protocol. A flush failure aborts the
whole attempt. An uncertain abort takes precedence over the staging error and
retains the transaction identity. An uncertain commit returns its identity
without issuing a compensating abort or replaying the buffered writes. Drop
aborts without flushing. The native runtime retains unresolved cleanup ownership.
The consuming commit API still needs explicit SQL state/error adaptation in
phase 2d, including SQLite cases that keep a transaction open after Busy.

Ten model cases passed. They cover nested rollback across tables, reverse and
bounded binary scans, undo/byte/depth limits, foreign and retired marks, stale
write upgrades, read-only completion after undo, failed reads, partial flush
failure, uncertain abort, drop and a lost commit reply. One case exhausts all
16,807 five-step schedules over seven write/savepoint operations. Its reference
saves whole maps at marks, independently of the implementation's undo log.

Three fresh-process two-shard Rocks cases passed. A statement rollback preserves
earlier writes while restoring remote index bytes; fully undone writes complete
against the original snapshot after another distributed writer commits; and a
lost commit reply resolves the original surviving effects as Commit. These are
KV histories, not claims that a Turso SQL statement has run over Mako yet.
Strict Clippy passed with native features and test hooks enabled. The upper
workspace minimum increases from 16 to 26 to retain the new ten model cases.

Commands in the existing pinned container:

```sh
CARGO_TARGET_DIR=/build/mako-upper/upper/target cargo test --locked \
  --manifest-path crates/Cargo.toml -p mako-kv --test staged
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-kv --features rocksdb-engine,test-hooks --test read_histories \
  --case staged_statement_rollback_keeps_earlier_cross_shard_writes \
  --case staged_rolled_back_writes_complete_against_the_original_snapshot \
  --case staged_unknown_commit_reply_resolves_the_original_effects_once
cargo clippy --locked --manifest-path crates/Cargo.toml -p mako-kv \
  --features rocksdb-engine,test-hooks --all-targets --no-deps -- -D warnings
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
```

The fixed-source upper gate passed all 79 stages in 202.800 seconds under its
unchanged 300-second deadline. All 315 source fingerprints match. It passed
187 distributed STO, 26 workspace and 29 sharding tests, with all 53 protocol
proof obligations and semantic controls retained. The report is
`/var/tmp/mako-turso-sql-build/mako-upper/upper/runs/20261129T080621-l0js5ln4/report.json`.
Logs and source evidence are in [staged-session-logs.sha256](staged-session-logs.sha256).
The checkpoint starts from `2a0804664`; `origin/mako-dev` was fetched and merged
before implementation and remains at `f5726dcfb`.

Review identified another lifetime case for the next checkpoint. The native
command lane sends idle heartbeats, but continuous foreground requests to one
owner can prevent its idle timer from refreshing other captured owners. Add a
concrete busy-reader history and maintain all participant leases during active
operations before qualifying long cursor workloads.

## Bounded continuation and active view lifetime

The next checkpoint adds owned cursors with private bounds, direction,
transaction identity and write generation. Each page obeys explicit row and
byte limits. A single lookahead row establishes whether a full page is the
last one. Byte-budget refusal leaves the continuation unchanged, so a caller
can retry with a larger budget. Writes and rollback invalidate old cursors;
reopening at the desired key is explicit. EOF remains distinct from truncation.
Scans still fetch one native row at a time; batching is later performance work.

A new native fixture first reproduced the active-reader lifetime bug. It read
owner zero every 100 ms for 32 seconds, without the command lane reaching its
five-second idle timeout. Owner one's unread participant expired and its later
read returned Conflict, attempt is terminal. Runtime access and scan-page
boundaries now maintain the original participants every five seconds. They
reuse the existing heartbeat operation and preserve its failure/identity rules.
Both the continuously active and idle 32-second histories passed after the fix.
A single RPC still has its existing timeout; this change does not refresh a
snapshot that has already expired.

A second native fixture first failed on valid 1,024-byte keys. The scan request
budget was 1,024 bytes for the entire envelope, so bounds alone could exceed it.
The checked request and matching protocol envelope budgets are now 4,096 bytes.
A runtime assertion covers two normalized bounds, an exact continuation key,
and the maximum coordinate/identity metadata. Field encoding and message tags
remain unchanged. The inner decoder and outer action still reject over-budget
requests. Native forward/reverse scans now cross the 64-row wire-page boundary
with seventy maximum-length keys, including an excluded lower bound.

All thirteen staged model cases passed. Three new cases cover continuation
through tombstones and binary prefixes, byte-budget retry and final-page EOF,
and refusal of foreign or invalidated cursors. All twenty native KV history
cases passed in fresh processes. The new large scan reads three 12 MiB values
in both directions, one row per bounded page, for 36 MiB per traversal without
truncation. The original collection budget remains 32 MiB. The protocol's old
wire-tag tests, new envelope boundary test and checked request roundtrip passed.

Strict Clippy passed after replacing three test byte arrays with equivalent
byte strings. The full native run preceded that notation-only edit; the large
cursor case was rerun afterward. Both failing reproducer logs, their retained
fixture paths and the first Clippy log are kept as evidence.

Commands in the same container:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-kv --features rocksdb-engine,test-hooks --test read_histories
cargo clippy --locked --manifest-path crates/Cargo.toml -p mako-kv \
  --features rocksdb-engine,test-hooks --all-targets --no-deps -- -D warnings
CARGO_TARGET_DIR=/build/mako-upper/upper/target cargo test --locked \
  --manifest-path crates/Cargo.toml -p mako-kv --test staged
CARGO_TARGET_DIR=/build/mako-upper/upper/target cargo test --locked \
  --manifest-path crates/Cargo.toml -p sto-core --features protocol \
  --test protocol_wire_compatibility
CARGO_TARGET_DIR=/build/mako-upper/upper/target cargo test --locked \
  --manifest-path src/cluster/Cargo.toml --no-default-features --features protocol \
  --lib full_scan::tests::full_size_bounds_and_cursor_fit_with_coordinate_metadata -- --exact
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
```

The fixed-source upper gate passed all 79 stages in 210.467 seconds under its
unchanged 300-second deadline. All 315 source fingerprints match. It passed
188 distributed STO, 29 workspace and 30 sharding cases, retaining all 53
protocol obligations and semantic controls. Its report is
`/var/tmp/mako-turso-sql-build/mako-upper/upper/runs/20261129T082135-3zbvqtxj/report.json`.
Logs and the report are recorded in [cursor-session-logs.sha256](cursor-session-logs.sha256).
Resumable commands, abandoned-session reclamation and the SQL state mapping
remain open.

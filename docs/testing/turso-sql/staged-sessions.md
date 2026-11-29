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

# Durable writer claim metadata

The participant journal can now persist one opaque writer claim with its
prepared redo. `PrepareWriter` records the physical table, byte prefix and
Shared or Reserved mode in the same transition as the rows. An empty prepare
still has an unresolved participant and retains its claim. Recovery obtains
the original transaction, participant lease and term from the enclosing
transaction descriptor.

Duplicate prepare must match both redo and claim. A caller cannot change the
scope, change the mode, add a claim to an old prepare or remove an existing
claim. Abort tombstones reject late claim-bearing prepares. Completion keeps
the metadata for duplicate delivery and outcome resolution; repeated completion
does not republish rows. The encoded prepare budget includes claim metadata.

This checkpoint adds durable representation, not native writer admission. The
runtime does not yet acquire or restore the reservation registry on behalf of
SQL. BEGIN IMMEDIATE and EXCLUSIVE remain unsupported. Existing transactions
continue to emit the original Prepare record.

## Format compatibility

The original journal record tags 0 through 3 keep their bytes. `PrepareWriter`
uses appended tag 4. The `Entry.participant` binary field preserves the original
Option tags 0 and 1 and their payloads. Tag 2 stores the original participant
payload followed by the writer claim. The decoder consumes exactly that tag's
fields, including when entries are nested in vectors or checkpoint maps. It
does not infer an old format from end-of-input.

An older reader rejects the new record or participant tag. It cannot silently
load a prepared writer without its claim. Entries without claims keep their
old encoding, including gateway receipts. All participating nodes will need the
new reader before SQL can emit claim-bearing prepares; downgrading such durable
state to an older reader is unsupported.

Scope decoding enforces the existing 1,024-byte key bound. Mode decoding accepts
only explicit byte tags 0 and 1. Unknown tags and truncated claims fail. A
claim-bearing participant must have prepared rows, possibly empty, and cannot
also carry a gateway receipt. Native checkpoint validation checks this invariant
as well. Log schema checks apply to both kinds of prepare.

The codec and journal adapters remain ordinary trusted Rust. Their tests and
source correspondence checks complement the previously verified reservation
decisions; this is not a claim of verified serialization or distributed admission.

## Histories and failures

Ten bounded tests cover old record and nested checkpoint encodings, mixed old
and new entries, immutable prepare metadata, tombstones, empty prepares, terminal
redelivery, original-identity restoration, unknown tags, every truncation of a
sample extended entry, key limits and the complete prepare byte budget. A
deliberate encoder mutation that changed Reserved to Shared failed the round-trip
test; the correct implementation then passed.

A native Rocks application history runs eight combinations of Shared/Reserved,
empty/nonempty redo and Commit/Abort. Each reopens the prepared database,
installs its checkpoint into another image, reopens after the decision, and
confirms that only completion publishes rows. The claim and redo remain together
through each step, and duplicate completion has no new row effects.

The shared log contract now runs claim-bearing empty prepares and immutable
duplicate checks against MemoryLog, synchronous LocalLog and Raft. All passed.
Strict Clippy initially found an obsolete large-enum expectation in production
after adding the new variant. Removing it exposed the same lint in the independent
legacy-format test fixture; that fixture now keeps the original expectation.
Both failures and the passing rerun remain in the logs.

## Qualification

The bounded upper gate passed 102 stages in 262.410 seconds under its unchanged
300-second limit. It ran 226 protocol scenarios, 48 workspace tests, 30 sharding
tests, production proofs and negative controls. The STO decision proof remains
77 verified with zero errors. All 337 upper-gate source inputs and all 248 inputs
in the separate frozen manifest matched after qualification.

The native gates passed 47 runtime library tests and 24 recovery tests. The latter
cover local and Raft log recovery, engine checkpoints, delayed materialization,
process restart and engine switching. All 32 Rocks API tests passed, including
replication, leader loss, migration and large values.

The SQL adapter gate passed 31 native SQL tests, six SQLite differential cases,
57 shared KV histories under the SQL dependency lockfile, pinned SQLite oracles
and strict SQL Clippy. Strict core and shared-package Clippy, affected-file
formatting and whitespace checks also passed. Turso's twelve-patch series is
unchanged. The CLI and full Turso core/corpus were not rerun for this journal-only
change.

The upper report is
`mako-upper/upper/runs/20261129T162338-1ruvzihr/report.json`; the SQL adapter report
is `runs/20261129T163139-UXAo2x`, relative to `/var/tmp/mako-turso-sql-build`.
Logs, failures, source manifest and report files are hashed in
[writer-journal-logs.sha256](writer-journal-logs.sha256).
The qualification base is `33edfb8d3a0adcd2c4f8349a12e662700f9612d4` plus the
recorded source hashes. Mainline was fetched and remains
`f5726dcfb5720d55e41345dfd86d84a00fbc9709`.

Commands ran in the build container with Rust 1.97.1:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8 SQL_BUILD_DIR=/build
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml --package mako-runtime --features logging,rocksdb-engine --lib
# The replication profile used the existing Masstree native library environment.
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml --package mako-runtime --features replication,rocksdb-engine --test log_contract --test rocks_local --test engine_checkpoint --test materialization --test reopen
cargo build --locked --manifest-path crates/Cargo.toml -p mako-runtime --features logging,rocksdb-engine --bin mako_manager
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml --package mako-rocksdb --features native-fixtures --test native
bash ci/sql.sh adapter
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
```

## Next work

Bind claims to native participant admission and all originally captured owners.
Renew active claims with participant progress; freeze before saving prepare;
restore before accepting new work; release only after confirmed physical abort
or installation. A lost reply must retain the original identity and protection.
Enforce the chosen prefix on scoped KV operations, including callers that bypass
staging. Keep retryable contention as a typed result so it cannot poison an old
reader. Mode-aware successor creation should acquire its final mode before the
new attempt is exposed. Qualify partial acquisition, restart and uncertain
completion before enabling SQL syntax.

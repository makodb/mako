# Native and public KV writer promotion

An already admitted Shared writer can now acquire Reserved ownership without
replacing its transaction or replaying its private writes. This supports the
storage side of SQLite's BEGIN IMMEDIATE over an unfinished RETURNING writer.
The SQL frontend still needs its explicit transaction-mode hook.

The native coordinator promotes every original captured owner. If an owner
returns contention or capacity refusal, it reverts every provisional success to
Shared before returning that refusal. Existing rows and read dependencies remain
in the original attempt. Once confirmation starts, a failure poisons the attempt;
it cannot return a healthy refusal after partially confirming Reserved ownership.

Each participant updates its held claim ID before returning a promotion result.
A lost reply therefore leaves the replacement claim attached to the participant
for cleanup. Repeated promotion, confirmation and reversal obey the bounded
registry's exact-token rules. A delayed token cannot target a later promotion.
Pending promotion rejects new mutations and locking. Maintenance renews the
replacement ID, and the admission elapsed-time check includes the final reply.

The wire appends promotion, confirmation and reversal as action tags 15, 16 and
17. Existing tags retain their values. Durable prepare stores the final mode
using the existing writer-claim record, so this change adds no journal format.
Prepared and uncertain ownership still releases only after physical completion.

Public native and staged KV sessions now allow Shared-to-Reserved promotion.
Typed refusal leaves the previous mode, overlay, savepoints and transaction ID
intact. Ordinary writes cannot weaken Reserved ownership, and savepoint rollback
retains it. Promotion of an admitted writer does not recapture its view or reject
an unrelated publication merely because the original capture is older. Its
commit still certifies the original OCC dependencies.

## Qualification

The native negative history first failed because mode changes were rejected.
An earlier run failed to compile its fixture because a mutable-reference array
unified two transaction lifetimes; that log is retained separately and is not
semantic negative evidence. The public staging negative history likewise failed
with InvalidArgument where promotion contention must return TryAgain.

The distributed histories cover partial refusal followed by Shared commit or
Reserved retry, all lost promotion phases, unavailable abort and exact-ID
resolution, mutation and lock refusal while provisional, duplicate requests,
stale tokens, real lease expiry during final reply delivery, and uncertain
prepare/commit after original private writes. The recovery fixture was corrected
to expect fresh-snapshot refusal while a prepared writer holds physical row
locks. The existing empty-reservation history still permits readers. Its failed
logs and both fixture directories are retained.

All 80 native runtime/claim tests and 24 recovery tests passed in fresh processes.
The complete upper gate passed 106 stages in 242.792 seconds under the unchanged
300-second limit, with 239 protocol scenarios, 57 workspace tests and 30 sharding
tests. All 82 STO decisions verified with zero errors.

All 66 shared KV histories and 32 Rocks API tests passed. The SQL adapter gate
passed 31 native SQL histories, six SQLite differential cases and the same 66 KV
histories under its own lockfile, plus the pinned SQLite oracles. The CLI gate
passed one unit test, eight tests with failure injection and seven production
tests. Its production dependency graph excludes test hooks. Strict core, KV,
runtime, SQL and CLI Clippy and affected-file formatting passed. The staging
suite passed all 37 tests. Turso's twelve-patch source series is unchanged, so
its core and full conformance corpus were not rerun for this storage change.

All 442 frozen inputs and 342 upper inputs matched after qualification. The
upper report is `mako-upper/upper/runs/20261129T192030-95qusutn/report.json`.
SQL and CLI runs are `runs/20261129T193256-ve6jI7` and
`runs/20261129T194130-aD78Hz`, relative to `/var/tmp/mako-turso-sql-build`.
The 148 retained artifacts are hashed in
[native-promotion-logs.sha256](native-promotion-logs.sha256).

The source is frozen at qualification base
`64470fc89f1a0be62159d2aef8a52fd9847637a3` plus the recorded hashes. Mainline was
fetched again and remains `f5726dcfb5720d55e41345dfd86d84a00fbc9709`.

Commands ran inside the build container with Rust 1.97.1:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8 SQL_BUILD_DIR=/build
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml --package mako-runtime --features logging,rocksdb-engine --lib --test writer_claims
# Recovery uses the existing Masstree native library environment.
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml --package mako-runtime --features replication,rocksdb-engine --test log_contract --test rocks_local --test engine_checkpoint --test materialization --test reopen
cargo build --locked --manifest-path crates/Cargo.toml -p mako-runtime --features logging,rocksdb-engine --bin mako_manager
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml --package mako-kv --features rocksdb-engine,test-hooks --test read_histories
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml --package mako-rocksdb --features native-fixtures --test native
bash ci/sql.sh adapter
bash ci/sql.sh cli
cargo clippy --locked --manifest-path crates/Cargo.toml -p mako-runtime --features logging,rocksdb-engine --lib --tests --no-deps -- -D warnings
cargo clippy --locked --manifest-path crates/Cargo.toml -p mako-kv --features rocksdb-engine,test-hooks --all-targets --no-deps -- -D warnings
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
```

## Next work

Pass the catalog namespace into scoped KV sessions and carry explicit IMMEDIATE
and EXCLUSIVE intent through Turso's transaction instruction. Enable IMMEDIATE
after the pinned SQLite lifecycle cases pass, including fresh BUSY retry,
existing-reader staleness, nesting-error precedence and live RETURNING promotion.
EXCLUSIVE reader exclusion and journal policy remain separate work in the
[implementation plan](../../plans/turso-sql.md).

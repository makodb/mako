# Native writer claim ownership

Native transactions can now request a Shared or Reserved writer claim on an
opaque physical table and byte prefix. Admission contacts every owner in the
transaction's original captured view. Shared claims permit concurrent ordinary
writers; Reserved conflicts with every overlapping foreign writer claim.
Disjoint prefixes can hold separate reservations. An empty prefix covers the
whole table.

The client checks the original read view before acquisition and again after
all claims have been acquired. A changed generation returns SnapshotChanged;
an outstanding physical writer with the same generation returns WriterBusy.
The check visits every original owner, giving a changed generation precedence
over contention. A changed storage epoch remains an error. Refusals retract all
partial claims and keep the original reader. Failed cancellation or transport
poisons the attempt and requires its existing abort/resolution path.

Admission fixes the scope and mode before private writer work is exposed.
Repetition is sticky. Changing an already admitted writer's mode is rejected;
the later shared KV integration must create a candidate with its final mode.
Native mutations outside the admitted table, warehouse or prefix fail before
staging. Even an empty key and empty value count as a private effect and cannot
use effect-free claim cancellation.

## Participant lifetime and recovery

Each claim belongs to the original transaction ID, participant lease and term.
The participant renews active claims with ordinary progress and heartbeat.
Prepare freezes the claim before appending PrepareWriter, including empty redo.
The participant releases ownership after confirmed physical abort or install.
Saving Complete alone does not release a live native participant's claim.

Idle cleanup aborts an abandoned unprepared participant and fences its old
requests before releasing the claim. Prepared claims require the authoritative
saved outcome. A worker that terminates with prepared or uncertain work fences
the store and retains ownership for recovery. A lost completion reply can occur
after physical release; the original client still keeps its identity and cannot
replay the body.

Authority recovery closes admission while retaining existing claim IDs and
owners. It restores every durable unresolved claim before reopening admission.
An exact frozen duplicate keeps its ID. Active claims cannot masquerade as
restored prepared claims. Conflicting restoration leaves the registry failed.
The native adapter remains trusted Rust; the bounded reservation decisions and
their existing proofs cover the rules it invokes.

Wire actions AcquireWriter and CancelWriter append tags 13 and 14; the
WriterClaim value appends tag 7. Existing tags retain their bytes. Scope and
mode decoding keep the durable metadata validation added in the preceding
checkpoint. All participants need the new reader before using these actions.

## Histories and failures

Six public native tests cover competing modes, empty terminal operations,
ordinary-writer concurrency, sticky admission, stale readers, disjoint prefixes,
whole-table overlap, invalid scope and attempts to change admission. A 35-second
history checks that reservation-only traffic renews the participant lease.

Thirteen private runtime histories cover two-owner partial acquisition and
capacity refusal, pending physical writers before and during acquisition,
lost acquire and cancel replies, empty partial completion, lost prepare followed
by unavailable abort, unknown commit and exact resolution without replay,
durable restart, saved completion before physical acknowledgement, abandoned
participant cleanup, fenced shutdown, and zero-byte private writes. Native
fixtures are preserved on failure and removed after success.

The initial native admission stub failed its first reservation test. A second
reproducer exposed SnapshotChanged where WriterBusy was required; the corrected
typed check passed while preserving the original reader and transaction ID.
The lifecycle test initially used an epoch cut to simulate authority loss.
An epoch cut deliberately retains existing protection, so that was an invalid
fault injection. The corrected history fences the store, checks that claims
remain through failed foreground cleanup, and confirms release after shutdown
aborts the native participant. Compilation failures in two added fixtures are
also retained in the logs.

The reservation-only history initially allowed a second reserved writer after
the first participant's 30-second idle expiry, even though the first client was
repeatedly calling admission. Scoped admission now runs the existing periodic
read-view maintenance before returning its sticky result. The history then
passed, including transfer to the second writer after confirmed abort.

## Qualification

The final bounded upper gate passed 102 stages in 225.079 seconds under its unchanged
300-second limit. It ran 230 protocol scenarios, 48 workspace tests and 30
sharding tests. The STO decision proof remains 77 verified with zero errors.
The report records 338 source inputs; all matched after the run. All 251 inputs
in the separate frozen source manifest matched as well. Strict core, runtime
and runtime-test Clippy and affected-file formatting passed.

The full regression run passed 65 runtime/claim tests, 24 recovery tests, 32 Rocks
API tests and 57 shared KV histories. The SQL adapter gate passed 31 native SQL
tests, six SQLite differential cases and the same 57 KV histories under the SQL
workspace's lockfile, plus pinned SQLite oracles and strict Clippy. The CLI gate
passed one unit test, eight tests with failure injection and seven production
tests; its production dependency graph excludes test hooks.

The final renewal correction changes only the new scoped-admission method and
its new native history. Existing KV, SQL and Rocks callers do not yet use that
method. Both frozen manifests and their exact two-file delta are retained.
After the correction, all 66 runtime/claim tests, strict runtime/test Clippy,
formatting and the complete upper gate passed again. Turso's twelve-patch series
is unchanged; its full core and conformance corpus were not rerun here.

The upper report is
`mako-upper/upper/runs/20261129T174513-lupxowxo/report.json`. The preceding full
regression's upper report is `mako-upper/upper/runs/20261129T171813-gnlmyh2e/report.json`.
SQL reports are `runs/20261129T173245-JhVtPk` and
`runs/20261129T174041-VxUfzK`, relative to `/var/tmp/mako-turso-sql-build`.
Logs, reports, failures and source manifests are hashed in
[native-writer-claims-logs.sha256](native-writer-claims-logs.sha256).
The qualification base is
`86e4c304004f9cdfbe973505ee2eb4e299220ab1` plus the recorded source hashes.

The main commands ran inside the build container with Rust 1.97.1:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8 SQL_BUILD_DIR=/build
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml --package mako-runtime --features logging,rocksdb-engine --lib --test writer_claims
# The replication profile used the existing Masstree native library environment.
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml --package mako-runtime --features replication,rocksdb-engine --test log_contract --test rocks_local --test engine_checkpoint --test materialization --test reopen
cargo build --locked --manifest-path crates/Cargo.toml -p mako-runtime --features logging,rocksdb-engine --bin mako_manager
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml --package mako-rocksdb --features native-fixtures --test native
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml --package mako-kv --features rocksdb-engine,test-hooks --test read_histories
bash ci/sql.sh adapter
bash ci/sql.sh cli
cargo clippy --locked --manifest-path crates/Cargo.toml -p mako-runtime --features logging,rocksdb-engine --lib --tests --no-deps -- -D warnings
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
```

## Next work

First qualify delayed final-check replies that cross the participant lease
interval. Admission needs an elapsed-time bound so an old successful reply
cannot announce a reservation after its participant has expired. This remains
an exit check before the shared KV and SQL APIs expose reserved mode.

Then bind the public shared KV interface to checked table/prefix scopes, including
direct puts and deletes and the legacy whole-table SQL entry point. Carry typed
admission through staging without poisoning a reader on contention. Add a
mode-aware successor that acquires its final claim before exposure and retains
the original reader on refusal. Then connect Turso's explicit IMMEDIATE mode
and qualify its SQL lifecycle against the pinned SQLite oracle.

The SQL frontend still rejects IMMEDIATE and EXCLUSIVE. Reader exclusion,
journal-mode policy, distributed failover/migration campaigns and broader
SQLite compatibility remain in the plan.

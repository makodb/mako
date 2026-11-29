# Native read ownership after participant completion

The Rocks storage boundary can now export an immutable base from a captured,
unmodified participant. The exported handle owns the original native snapshot
and database root independently of the STO transaction and its affine worker.
It can be read from multiple threads after commit, abort, worker reuse or
worker shutdown. It never captures a replacement snapshot.

The handle excludes all later effects, including its exporting transaction's
own writes. A SQL session must overlay its own known committed changes. Reads
through this handle register no OCC dependencies and cannot authorize a later
write upgrade. Distributed cut certification, decision authority, route pins,
lease renewal and expiry remain the runtime's responsibility. This checkpoint
adds the physical capability; no SQL or distributed client uses it yet.

## Storage contract

- `ParticipantBackend::export_read_view` is optional. Unsupported engines reject
  it without changing the attempt. The Rocks adapter requires prior capture and
  an executing, unmodified transaction. Export after writes or prepare fails.
- Repeated exports share the original native view. Up to 128 distinct exported
  views may exist per database. Clones share one reservation, released by the
  last owner. Capacity refusal leaves the original participant usable.
- Point reads preserve payloads and tombstone timestamps. Scans preserve binary
  ordering, inclusive/exclusive bounds and direction. Each scan accepts at most
  4,096 rows and charges payloads plus per-row overhead against the existing
  physical command byte limit. Limit or byte-budget failure returns no partial
  page and leaves the immutable view usable.
- Table ownership is checked against the original database. Tables absent from
  the captured catalog remain absent even if created later. Native maximum-key
  bounds work without rejecting the synthetic successor used internally.
- Every read checks database health and storage epoch before and after access.
  Ordinary writes do not invalidate the view. Fencing and generation replacement
  refuse further access; old generation files remain pinned until the last view
  drops. No raw-pointer lifetime extension or new unsafe code is introduced.

The export count bounds live handles, not the bytes of native history pinned
by a long-lived reader. Runtime lease and resource policy must bound that
retention before exposing the feature to SQL clients.

## Qualification

The new physical histories cover repeated export, capacity exhaustion, last-owner
release, preserved root ownership, concurrent reads after worker/database-handle
drop, tombstones, unseen tables, scan bounds, maximum keys, output budgets and
fencing. The checkpoint replacement history now proves an exported view refuses
access after publication while retaining its old files until release.

The adapter histories check commit, abort and worker reuse, original values and
timestamps, untouched tables, ordering, foreign tables, captured catalogs and
capacity/fence error mapping. These run in fresh processes alongside the existing
shared storage contract and retained-view history.

The fixed source passed all 32 `sto-rocksdb` tests and both `mako-storage-api`
tests. All four Rocks adapter cases, 28 KV histories and 30 Rocks API cases
passed, with the adapter/KV/API histories run in fresh processes. Strict Clippy
passed for the three changed storage packages. All eight production executables
were rebuilt and passed the Rocks-only dependency and symbol audit.

The upper gate passed all 79 stages in 206.895 seconds under its unchanged
300-second deadline. Its 317 source fingerprints and three new source-file
hashes match. It retained 190 distributed STO, 36 workspace and 30 sharding
tests, all 53 production protocol proof obligations and the semantic controls.
The physical adapter remains trusted; this does not prove a distributed
retained-handle protocol that has not been implemented yet.

Commands used the pinned Rust 1.97.1 container:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8
cargo test --locked --manifest-path crates/Cargo.toml \
  -p sto-rocksdb -p mako-storage-api --all-targets \
  --features sto-rocksdb/test-hooks -- --test-threads=1
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-storage-rocksdb --lib
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-kv --features rocksdb-engine,test-hooks --test read_histories
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-rocksdb --features native-fixtures --test native
cargo clippy --locked --manifest-path crates/Cargo.toml \
  -p sto-rocksdb -p mako-storage-api -p mako-storage-rocksdb \
  --features sto-rocksdb/test-hooks --all-targets --no-deps -- -D warnings
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
```

Raw logs and the upper report remain under `/var/tmp/mako-turso-sql-build`;
their relative paths and hashes are in
[owned-read-view-logs.sha256](owned-read-view-logs.sha256). The upper report is
`mako-upper/upper/runs/20261129T102327-c8vd1xbl/report.json`. Turso and the SQLite
oracles were unchanged and were not rerun. The latest mainline fetch remained
at `f5726dcfb5720d55e41345dfd86d84a00fbc9709`.

## Next work

Add separately leased distributed read handles that keep the original route
protection after participant completion. Bind every handle to the original
attempt, physical owner and lease, retain bounded state, renew busy and idle
readers, and reject lost owners or expired handles. Publish the usable client
view only after all participants confirm the terminal outcome. An uncertain
commit must preserve its transaction identity and must not become a rollback
or a refreshed reader. Then connect the retained base plus known committed
overlay to the shared KV session and Turso's logical lifecycle.

Explicit writer reservations, stale upgrades, active-write rollback/cursor
invalidation and full SQL outcome mapping remain open in phase 2d. Masstree
retained snapshots and the SQL catalog/index adapter remain required.

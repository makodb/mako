# KV read histories before SQL integration

The initial four deterministic histories characterize the existing `mako-kv` OCC
interface on two real RocksDB shards. All four passed, plus the child-process
entry point. They confirm that commit certification is too late for SQL result
delivery. These tests preserve the legacy API behavior; passing them does not
qualify it for SQL. The initial history checkpoint is `39571a2c9`.

The point history is:

1. Seed `(a, b) = (0, 0)` on separate participants and commit.
2. The reader obtains `a = 0` from the first participant.
3. Another transaction commits `(a, b) = (1, 1)` atomically.
4. The reader obtains `b = 1` from the newly contacted second participant.
5. Reader commit returns Busy because its earlier dependency changed.

The observed `(0, 1)` prefix is neither committed state. The same schedule with
an absent key, or an empty range, exposes an earlier absence alongside a later
marker from another participant. In each case commit detects the inconsistency,
but the application already received the unchecked observations.

A fourth history checks successive bounded scans on one participant. A writer
updates both rows after the first page. The second page still reads the old
local Rocks snapshot, and commit subsequently rejects that stale dependency.
This checks local paging; it does not yet cover one logical range divided
across migrating shards.

## Fixture and results

`crates/mako-kv/tests/read_histories.rs` uses `RuntimeBackend` directly, without
the Rocks facade. Its fixture starts two shard runtimes in separate processes.
Read/write order comes from synchronous operation completion, without sleeps
between transactional operations. The child reads its checked-in test binary's
configuration from a unique directory, exits on owned stdin closure, and has
bounded readiness and shutdown waits. Failures retain data, config and logs.

Inside the build container:

```sh
CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8 \
  python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-kv --features mako-kv/rocksdb-engine --test read_histories
```

All five fresh-process cases passed. The first invocation refused a stale
Cargo lockfile after adding the JSON fixture dependency; the offline update
only added `serde_json` to `mako-kv`'s lock entry. The locked retry passed.
The default normal/build dependency graph still contains no runtime, engine,
RPC or SQL frontend. Production code is unchanged since `21c340780`.
Logs, the default dependency tree and source hashes are retained in
[read-histories-logs.sha256](read-histories-logs.sha256).

## Required next work

An execution-time validation candidate would withhold each new result until
all retained point, absence and range dependencies have been rechecked across
all participants. Existing STO object callbacks can recheck observations, but
there is no complete public distributed operation that supplies this guarantee.
The current prepare/validate operation locks and freezes writes; it cannot be
reused as a nonterminal read check.

The subsequent [SQLite oracle comparison](read-view.md) rejects incremental
validation alone as the SQL read contract. Before adopting any replacement,
prove what histories it admits and compare them with the pinned SQLite oracle. An opaque, serializable prefix is not by itself
a promise of SQLite's fixed read snapshot. Cover a writer that changes only an
as-yet unread key as well as the mixed-state counterexamples above. A stronger
snapshot implementation may need retained history or a qualified distributed
read boundary. That decision remains open.

Any new operation must retain routing protection, handle callback/RPC failures,
reject partial distributed installation, and keep prior observations after
savepoint rollback. The new result must not reach Turso or its caller on failed
validation. Qualify those rules in the protocol model and both storage adapters
before enabling SQL result delivery.

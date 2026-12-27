# SQL BEGIN IMMEDIATE over Mako

Turso now passes explicit IMMEDIATE and EXCLUSIVE intent to the logical
provider. Mako implements IMMEDIATE with the existing distributed writer
reservation. The reservation covers the SQL catalog namespace, so independent
namespaces in one physical table can reserve concurrently. Ordinary writers
retain their existing concurrent OCC behavior.

The provider callback is synchronous, matching Mako's current command lane.
It cannot yield after acquiring ownership and leave an unacknowledged promotion
behind an abandoned BEGIN statement. The existing asynchronous ordinary begin
callback is unchanged. EXCLUSIVE remains explicitly unsupported until its
reader-admission and journal-mode policy is implemented.

A fresh failed BEGIN aborts its candidate before returning BUSY. The same
prepared statement can retry without reset, including after the competing
transaction publishes changes. Refusal over an existing reader preserves that
reader. A stale view returns BUSY_SNAPSHOT, primary code 5 and extended code 517.
This also corrects Turso's previous numeric mapping of that error to 5.

An existing writer promotes within its original transaction. This includes an
unfinished autocommit INSERT RETURNING. Savepoint undo retains a successful
reservation. Nested BEGIN attempts acquire ownership before reporting the
nesting error, and contention takes precedence over that error. These rules
match the checked-in SQLite 3.50.4 C oracle. Unknown commit outcomes keep the
original identity and fence the SQL connection after exact-ID resolution.

The adapter now uses the checked public scoped-KV constructor for metadata,
ordinary reads and writes, and successor transactions. It adopts a candidate
only after admission and savepoint setup succeed. Failure leaves any previous
reader intact. The catalog prefix bytes are unchanged.

## Qualification

The original native test failed at the old frontend's unsupported-mode guard.
The existing-reader case then exposed the incorrect BUSY_SNAPSHOT numeric code;
its diagnostic run confirmed the correct enum variant with the wrong code.
Those logs and all three native fixture directories are retained. The new model
test initially expected TxError instead of TransactionAlreadyActive; correcting
that assertion required no production behavior change.

The focused native histories cover repeated BUSY retries beyond lane capacity,
existing readers, nesting precedence, unfinished RETURNING writers, savepoints,
empty reservations, retained-source successors, namespace isolation, connection
drop, unsupported EXCLUSIVE without losing an existing transaction, and lost
commit replies without replay. The CLI history covers commit, reopen and
rollback on EOF. The logical model records exact mode dispatch and lifecycle;
distributed contention is tested by the native histories.

The complete bounded upper gate passed 106 stages in 263.213 seconds under the
unchanged 300-second limit. All 16 storage tests and strict storage Clippy passed.
The logical frontend passed all 42 model tests, and the native Turso snapshot
upgrade test verified primary and extended error codes. Turso's core suite
passed 1,870 tests with nine existing ignored tests.

All 41 native SQL histories, six SQLite differential cases and 66 shared-KV
histories passed, along with the pinned C oracles and strict SQL Clippy. The full
Turso SQL corpus passed 23,360 cases with its existing 873 skips unchanged.
The CLI passed one unit test, nine process tests with failure hooks and eight
production process tests. Strict CLI Clippy passed, and its production
dependency graph excludes test hooks. Affected-file formatting and whitespace
checks passed.

The thirteen-patch Turso series reproduces from a fresh checkout of
`a574b02af3fd637a620b62525c6b62250c887654`, producing tree
`cf8b1b21c2a2da2b4deb67aa0be9bc1e7bcc5ea0`. Qualification starts from Mako commit
`2339d256cdf4b8d06db429d54acb4784fa631049` plus the frozen source manifest.
All 5,262 frozen inputs and 342 upper-gate inputs matched after qualification.
The 163 retained artifacts are hashed in [immediate-logs.sha256](immediate-logs.sha256).
Mainline was fetched again and remains
`f5726dcfb5720d55e41345dfd86d84a00fbc9709`.

The upper report is `mako-upper/upper/runs/20261129T200449-hg8u2rjc/report.json`.
The adapter and CLI runs are `runs/20261129T200918-A75C3F` and
`runs/20261129T201926-d73f3Q`. The full SQL corpus run is
`runs/20261129T201033-nfkfJt`. Paths are relative to
`/var/tmp/mako-turso-sql-build`.

Commands run inside the build container with Rust 1.97.1:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8 SQL_BUILD_DIR=/build
bash ci/sql.sh storage
bash ci/sql.sh adapter
bash ci/sql.sh cli
export CARGO_TARGET_DIR=/build/target
bash ci/sql.sh model
bash ci/sql.sh core
bash ci/sql.sh conformance
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
```

## Next work

Expose an explicit WAL-compatible logical policy and implement EXCLUSIVE using
the qualified writer reservation under that policy. Keep rollback-journal modes
as separate compatibility work, with scoped reader admission, retained-reader
ownership and pending-lock behavior. Mako owns durability in either case. This
checkpoint does not close full SQLite compatibility, Masstree snapshots or
distributed SQL recovery.

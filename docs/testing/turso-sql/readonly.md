# Read-only SQL connections

`Database::connect_readonly` opens an initialized Mako SQL namespace with a fixed
read-only access mode. Other connections can still publish changes, and reads
follow the ordinary snapshot rules. The frontend reports the handle as read-only;
`PRAGMA query_only=OFF` cannot enable persistent writes. Mako also checks write
admission and storage mutations before staging their effects.

The frontend and provider distinguish a reserved BEGIN from an actual write.
Read-only DEFERRED leaves the storage view uncaptured until the first read.
Read-only IMMEDIATE and EXCLUSIVE capture a read view immediately without
reserving writer ownership. A separate writer can begin and update in all three
cases. Under rollback policy, its COMMIT waits for a captured reader to finish;
under WAL policy it can commit while that reader retains its old view.

Native histories check READONLY code 8 for ordinary and zero-row writes,
RETURNING, DDL, index changes and metadata writes. Failed statements preserve
explicit transactions and savepoints. Bound read cursors keep their returned
rows after a refused write, and release their view on completion, reset or drop.
Reopened read-only handles see later committed values. The corpus runner now
accepts read-only Memory and TempFile configurations as isolated main-database
namespaces. These configurations do not qualify SQL TEMP schema support.

Same-policy journal requests and local rollback variants remain allowed. A
read-only attempt to change the durable journal policy returns READONLY before
writer admission. The two journal histories verify that candidate cleanup keeps
the header unchanged and permits a writable connection to continue and change
policy after the read-only handle closes.

That policy error is a known difference from SQLite file locking. The retained
SQLite 3.50.4 probe returns IOERR_LOCK, extended code 3850, when a read-only WAL
handle alone attempts DELETE. With another idle writable WAL handle it returns
BUSY, code 5. Mako returns READONLY, code 8, in both cases. This checkpoint does
not establish exact physical file-lock error parity. SQL TEMP, defensive
configuration, other error classes, and C reset/finalize compatibility remain
open. In particular, Turso currently treats schema_version assignments as a
no-op; fixture loading must verify that cookie instead of assuming it changed.

Both engines pass all 111 native SQL tests, six SQLite differential cases and
the eight new read-only cases with test hooks disabled. SQL and runner strict
Clippy checks pass. The logical frontend model passes 74 cases, including two
new read-only dispatch histories. The core suite passes 1,874 cases with nine
existing ignores. The rebuilt SQLite 3.50.4 oracle passes 24 persistent write
refusals, 12 transaction histories, six cursor lifecycles and a read-only memory
creation refusal. Its source is now part of the regular adapter/oracle CI gates.

Each engine's corpus gate passes two runner tests and 147 upstream cases with
no failures, framework errors or skips. The selected files cover comparison,
bound rowids, composite index order, and query_only. The ON keyword exposed an
existing query_only parser rejection; patch 20 adds keyword handling and keeps
the failed history. General pragma parsing remains broader compatibility work.
Production SQL dependency checks exclude corpus libraries and test hooks.

The frozen implementation tree is `c9727f1472e9aa63bec143cc7c363315ba6e04a4` over
`387ddbda044424196c1cf44a3fee76aa6a14682f`. The 20-patch Turso tree is
`ed08a7d840553fca1b918754a3fe5fd631a14059` over upstream
`a574b02af3fd637a620b62525c6b62250c887654`. Qualification source hashes remain
unchanged. The [artifact manifest](readonly-logs.sha256) records source, commands,
reference probes, failed fixtures, passing logs and corpus inputs under
`/var/tmp/mako-turso-sql-build`.

Shared KV, runtime, physical engines and transaction formats are unchanged.
Prior replica, multi-owner, CLI, upper and sanitizer results were not repeated
for this connection flag. Typed SQLite fixture loading and the full applicable
Mako corpus are next. The earlier 23,360-case corpus still uses native Turso
storage; full SQLite support is not complete.

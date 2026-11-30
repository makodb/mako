# Journal options and reusable coordinator workers

The logical SQL backend accepts all six SQLite journal-mode names. OFF is a
connection-local rollback-concurrency setting, alongside DELETE, PERSIST,
TRUNCATE and MEMORY. A new connection to a rollback database reports DELETE.
Switching between WAL and OFF uses the same staged header, original connection
membership and exclusion rules as the other runtime transitions.

Mode requests use SQLite's case-insensitive prefix matching. An empty string
selects DELETE. Unknown strings, including `mvcc`, `experimental_mvcc` and
`wal2`, query the current mode. Turso's compiler also accepts numeric pragma
arguments, preserving their spelling and sign without evaluating them. Large
exponents therefore reach the logical provider as unknown names. Both assignment
and parenthesized PRAGMA syntax preserve transaction state on these queries.
None of these requests selects Turso's native persistent storage.

Mako retains its durable atomic commit and recovery contract under OFF.
Statement failure, savepoint undo, transaction rollback and process death do
not disable that contract. SQLite documents ordinary rollback under OFF as
undefined and permits partial or corrupt effects after some failures. The
native tests check Mako's stronger guarantees separately from SQLite's defined
successful paths. See the [SQLite journal-mode documentation](https://www.sqlite.org/pragma.html#pragma_journal_mode).

The pinned SQLite 3.50.4 oracle asserts 215 independent database histories:

- 192 combinations of initial mode, transaction state and string request.
- 12 histories covering numeric and keyword requests in both pragma syntaxes.
- 10 OFF/WAL transitions completed by Done, reset, finalize, rollback or interrupt.
- One history for OFF's local lifetime, DDL/index operations, blocked commit and reopen.

Seven new native tests compare those behaviors and verify Mako rollback.
The new CLI process history kills an OFF-mode writer with private data and
schema, then verifies that committed data survived and private effects did not.
It also exercises abbreviated names, unknown MVCC names and mode reset across
process reopen. Initial negative controls reproduce the old OFF rejection and
the compiler's numeric-argument rejection. Their sources and failed fixture
are preserved with the passing results.

The first broad run exposed a shared-KV worker-lifetime bug. Each transaction
started a new OS thread, but Masstree permanently registers those threads.
A separate reproducer on one long-lived SQL database failed at read iteration
251 with `Native(ThreadLimit)`. The fix lazily starts one persistent OS thread
per configured coordinator lane. Each attempt still creates and destroys its
own client and native worker. Completion waits for that destruction before
publishing a reusable lane; a panic joins the failed thread before exposing its
original transaction ID to recovery. Idle workers hold no strong runtime owner,
and shutdown joins them before destroying the node. No native limit was raised.

The request matrices now use independent logical namespaces on one shared
runtime. This preserves all 192 combinations without repeatedly starting entire
clusters. Masstree still bounds lifetime registrations of distinct threads, so
unlimited runtime restarts inside one process are not claimed. New regressions
exercise 600 SQL reads with writes and index checks, 600 cross-shard KV
transactions alternating commit/rollback/drop, and a worker panic after commit.
The panic history resolves the original ID twice and verifies that a replacement
worker sees committed effects without leaked private writes.

Qualification passes all 100 native SQL histories and six differential cases
on each storage engine. Both engines also pass all 85 shared-KV histories in
the core workspace and again under the SQL workspace dependency graph. The
Rocks API passes all 65 cases, including its Masstree and replication histories;
shared-KV unit cases, engine-free KV/facade cases and strict shared Clippy pass.
The bounded upper gate passes 116 stages in 201.53 seconds.
Each CLI suite passes one unit case, 13 hook-enabled
process cases and 12 production process cases, plus strict Clippy and the
production dependency check. Turso passes 72 frontend model cases, 1,874 core
cases with nine existing ignores, and 23,360 SQL corpus cases with 873 existing
skips. Patched-source replay and component accounting also pass.

The full native/differential/CLI qualification uses implementation tree
`2421143d8b181df6463bfcb4c5d9c5b91fef04c3` over `17d67416d`. The 19-patch Turso tree is
`031524f8981e909bab945e17e7641671f697f5a8` over upstream
`a574b02af3fd637a620b62525c6b62250c887654`.
The [artifact manifest](journal-options-logs.sha256) retains frozen inputs,
source patches, commands, passing results and failed controls under
`/var/tmp/mako-turso-sql-build`. Final source hashes match those inputs.

This does not qualify the complete journal-mode/application API. Defensive
connection configuration, temporary/attached databases, distributed lease
failover and the wider SQL recovery and cancellation checks remain open.
The shared KV thread lifetime changed and its callers were requalified. Wire
and journal formats and physical engines are unchanged. The upper gate ran;
physical-engine sanitizer campaigns were not repeated here. The next step
is distributed SQL recovery qualification, starting with frontend connections
through participant/leader replacement and original outcome resolution.

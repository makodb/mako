# Connection-local rollback variants

Rollback-policy connections now accept `PRAGMA journal_mode=PERSIST` and
`TRUNCATE`, alongside DELETE. The setting belongs to the connection, survives
transaction rollback and resets to DELETE when a new connection opens. The
durable database policy remains rollback. Mako owns the transaction log, so
these variants do not create local SQLite journal files.

SQLite ignores recognized journal-mode requests once storage has been modified
in the current transaction. The adapter now tracks successful KV writes for this
purpose. Savepoint undo preserves that fact. Writer reservation alone does not
count as modification, and a new physical transaction starts unmodified. A cookie
write counts even when its value is unchanged, matching `PRAGMA user_version=0`
in the pinned SQLite oracle.

The logical tree skips byte-identical replacements while retaining the original
value dependency. The direct storage test first failed because the previous
implementation staged a write. Turso already skips ordinary no-op table updates,
so the native snapshot history passed before this change. It remains a regression
check that `changes()` counts the row and a foreign snapshot can still upgrade.
Real row changes and unchanged cookie writes still return BUSY_SNAPSHOT for that
upgrade.

Mode queries and variant changes preserve transaction state, savepoints, reader
identity and Pending exclusion. They do not release a blocked writer's gates.
Two new native histories first failed because the adapter rejected local variants
and rejected recognized requests in modified transactions. The fixed adapter
passes all five new native histories, including read-only completion with Pending,
connection independence, savepoint undo and modification-sensitive changes.

## Qualification

The storage suite passes all 23 tests and strict Clippy. The formal SQLite 3.50.4
oracle passes the same five groups through `--check-rollback-variants`, included
in adapter and oracle CI. Full qualification passes 66 native SQL histories,
six SQLite differential cases and 69 linked KV histories. CLI checks pass one
unit test, 11 histories with test hooks, ten production histories, strict Clippy
and the production dependency check. Strict SQL Clippy and changed-file
formatting, shell syntax, Python parsing and whitespace checks also pass.

The storage, adapter and CLI runs are `20261129T235517-4jYYWM`,
`20261129T235558-d4idN6` and `20261130T000622-xwJmSX` under
`/var/tmp/mako-turso-sql-build/runs`. All 5394 frozen inputs match the qualified
source based on `4d759f5d1f0ec08b90d6ce90e683a86991aae883`.
Runtime, protocol and physical engine sources are unchanged. The 432 shared
runtime inputs and 351 upper-gate inputs match their previous qualification.
Turso's fifteen-patch tree remains `66354d8e671c4df181a9a5a999046746311f2568`,
retaining the previous core and corpus results.
The [artifact manifest](rollback-variants-logs.sha256) records 40 artifacts,
including qualification logs, source hashes and preserved failing fixtures.

This change does not switch a database between WAL and rollback, enable MEMORY
or OFF, or establish complete SQLite compatibility. Mode transitions need the
distributed connection-ownership work described in the implementation plan.

The subsequent [MEMORY checkpoint](memory-policy.md) adds that local variant
and qualifies its rollback and exclusion behavior on both engines.

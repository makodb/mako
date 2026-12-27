# Journal-query cursor lifetime

A suspended `PRAGMA journal_mode` query now holds later implicit SQL work open
on its connection, matching SQLite. It opens no storage transaction by itself.
The final journal cursor commits deferred writes on Done, reset or close.
Sibling data readers keep their view. Explicit COMMIT, SAVEPOINT and RELEASE
return BUSY while the journal cursor remains active; DROP TABLE and DROP INDEX
return LOCKED. ROLLBACK and ROLLBACK TO remain available.

Joined writes use statement savepoints where needed. ABORT removes only the
failing statement, FAIL retains its partial changes, and schema reprepare keeps
prior private changes. Deferred foreign-key failure and interruption roll back
the deferred transaction. A declined BUSY during implicit completion also
rolls it back, including reset and close. The reset fix also covers buffered
RETURNING. Failed cleanup reports both the original error and the cleanup
failure. Lost commit replies preserve the original transaction identity and
never replay its writes.

Turso patch 16 tracks journal statements separately from data writers and
storage readers. This lets later writes join the connection while preserving
writer exclusivity and actual read-view ownership. Mako remains the sole
transaction, replication and recovery authority; no pager or frontend log
stores persistent SQL data.

## Qualification

Both Rocks and Masstree pass all 77 native SQL histories, six SQLite
differential cases and strict adapter Clippy. Each CLI passes one unit case,
11 process cases with hooks, ten production process cases, strict Clippy and
the production feature audit. The CLI runs are `20261130T033114-IjcVfg` for
Rocks and `20261130T033522-btRbpU` for Masstree.

The pinned SQLite 3.50.4 oracle passes 13 groups. Nine new Mako native histories
pass in focused Rocks runs. The model suite passes 68 cases, including pending
I/O, unknown commit and failed cleanup. Negative runs reproduce immediate
publication, incorrect COMMIT acceptance, schema loss, a pager rollback on a
logical connection, dropped cleanup detail and a leaked write after BUSY reset.
Two failing native fixtures remain preserved.

The patched frontend passes 1,870 core tests with nine existing ignored tests.
Its native SQL corpus passes 23,360 cases with 873 existing skips. This corpus
checks Turso's frontend and pager behavior; it is not a claim that all of those
statements have run over Mako. The native adapter histories and pinned SQLite
comparisons separately check the Mako integration.

Qualification uses implementation tree
`e5995454108304c3f4dba2e36186927e38b0fce2` over `18be0da4e` and Turso tree
`7449f92041e7f2749c1ab90e787be750ae4bb1a3`. Shared KV, runtime, protocol, logical
tree storage and both physical engines are unchanged. Their component gates,
the bounded upper gate and sanitizers were not repeated for this frontend
change. Changed-file formatting, patch replay and source-identity checks pass.

The [artifact manifest](journal-query-logs.sha256) records 77 files containing
commands, source hashes, results and failed-fixture inventories under
`/var/tmp/mako-turso-sql-build`. Runtime switching between
WAL and rollback, OFF, broader distributed SQL recovery and the remaining
SQLite compatibility work are still open. The next step binds connection
ownership for runtime transitions, using the existing lease and exclusion
contracts and the already passing SQLite transition oracle.

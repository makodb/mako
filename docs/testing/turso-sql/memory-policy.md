# MEMORY journal policy

Rollback-policy databases now accept `PRAGMA journal_mode=MEMORY`. The setting
belongs to the connection, survives transaction and savepoint undo, and resets
to DELETE on a new connection. It uses the existing rollback policy's Reserved
writer ownership, Pending reader exclusion and transaction completion rules.
Mako's configured log still owns durability. This SQL setting does not change
log persistence or introduce a Turso journal.

Recognized mode requests after storage modification keep the old mode, including
after savepoint undo. Queries and local changes preserve transaction state.
MEMORY retains statement ABORT, named savepoint and schema rollback. A COMMIT
that returns BUSY keeps the original writer and excludes new readers until the
existing readers finish. EXCLUSIVE also keeps the existing reader rules.

Two new native histories and three extended histories compare these behaviors
with SQLite 3.50.4. The first native run fails at the MEMORY request against the
previous adapter. The change adds one enum variant to the existing mode parser;
no transaction, storage, wire, journal or frontend lifecycle code changes.
The expanded SQLite oracle passes seven groups, including all local variants
under eight modification/transaction states.

## Qualification

Both Rocks and Masstree pass all 68 native SQL histories, six SQLite differential
cases and strict SQL Clippy. Each CLI run passes one unit case, 11 process cases
with hooks, ten production process cases, strict Clippy and the production
feature audit. The runs are `20261130T025225-Ohj3vT` for Rocks and
`20261130T025612-nzZ90o` for Masstree. Changed-file formatting and whitespace
checks pass.

The implementation is based on `800aa4086` with tree
`fea5059f33ab0d087da3dbc8fbd179a6c2c08be9`. The qualification script checks that
the source stays fixed through both engines. Turso's fifteen-patch tree remains
`66354d8e671c4df181a9a5a999046746311f2568`. Shared KV, runtime, protocol,
logical storage and physical engine sources are unchanged; their previous
checks remain applicable. The bounded upper gate and component sanitizers were
not repeated for this parser-only production change.

The [artifact manifest](memory-policy-logs.sha256) records source hashes,
commands, full test logs and the preserved failing fixture under
`/var/tmp/mako-turso-sql-build`. Runtime switching between WAL and rollback,
OFF, broader distributed recovery and the remaining SQLite compatibility work
are still open. The next check covers the PRAGMA result cursor lifetime before
binding connection ownership for runtime transitions. SQLite can keep a later
writer private while a journal-mode query remains suspended, even though the
query itself did not start a storage transaction.

# Logical commit admission

Turso's logical provider can now admit commit before the frontend changes
autocommit or releases statement state. This synchronous callback must preserve
the original transaction, private effects and savepoints on BUSY. A successful
admission stays owned through physical commit, rollback or uncertainty. Once
commit begins, I/O resumption completes that original outcome without requesting
admission again.

Explicit COMMIT and outermost RELEASE keep their transactions on BUSY. Deferred
foreign-key validation still precedes admission and preserves the outermost
savepoint on refusal. Automatic writes retry admission while the busy handler
requests it, without executing their DML again. Once the handler declines, the
frontend rolls back the known private write and lets a later caller step restart
the statement, including RETURNING rows. Sibling read cursors retain their
original snapshot. Reset or finalize during the handler's wait aborts the write.
Cleanup failure returns an error containing both BUSY and cleanup failure; it
must not permit a new attempt.

The callback defaults to success. Mako still uses its qualified WAL-compatible
policy at this checkpoint. The next adapter change will request the existing
distributed reader exclusion operation for rollback-policy commits.

## Qualification

Three new model histories failed against the previous frontend: explicit COMMIT
lost its transaction state, outermost RELEASE lost autocommit state, and automatic
RETURNING completion left its writer active after BUSY. A fourth test confirmed
that deferred foreign-key failure already preserved the outermost savepoint.

The fixed model passes all 54 histories. Eleven new cases cover the basic
refusals, busy-handler retry without DML replay, reset/finalize during the wait,
sibling snapshots, cleanup failure, pending commit I/O, dropped explicit COMMIT,
and plain or ON CONFLICT FAIL writes. One initial busy-handler test stepped
before its requested delay had elapsed; the corrected test honors the returned
Sleep duration. The negative and intermediate logs are retained.
These Rust histories need provider failure injection and live statement state
that the SQL corpus format cannot express.

The six changed Turso files were qualified in an isolated source tree. Its core
suite passed 1,870 tests with nine existing ignored tests. The unchanged SQL
corpus passed 23,360 cases with its existing 873 skips. Independent patch replay
and the complete fifteen-patch series both produce tree
`66354d8e671c4df181a9a5a999046746311f2568`. The transfer verified every destination
against the previous qualified tree before copying the six files.

Native qualification passes all 49 SQL histories, six SQLite differential cases,
69 SQL-linked KV histories, the pinned C oracles and strict SQL Clippy. The CLI
passes one output-failure unit test, ten hook-enabled process cases, nine
production process cases, strict Clippy and its production dependency check.
SQL ran in `runs/20261129T231451-kcthpF`; CLI ran in
`runs/20261129T232446-u5jwct`, relative to `/var/tmp/mako-turso-sql-build`.

All 5379 frozen inputs, 432 shared source inputs and 351 inherited upper inputs
matched after qualification. The base is
`6eb90b9ca03774eb5d86dab81e04cf9e6083ec86`. Shared KV, native storage, protocol and
upper-gate source remain unchanged from the
[exclusion request checkpoint](exclusion-requests.md), whose qualification is
inherited. The 48 logs and manifests are hashed in
[precommit-logs.sha256](precommit-logs.sha256). The final mainline fetch remains
`2991e626d82d9723db8754462be891f95d588bc7`, already merged.

Rollback policy selection, database-wide mode changes, Masstree retained views
and broader distributed SQL recovery remain open. Passing the frontend corpus
does not establish complete SQLite compatibility over Mako.

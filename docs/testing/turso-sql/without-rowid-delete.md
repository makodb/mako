# DELETE with primary-key row identities

Turso rejected every DELETE from a WITHOUT ROWID table. Its protected deletion
path collected integer rowids, so removing that restriction alone could not
identify rows with composite keys.

DELETE now collects primary-key tuples into an ephemeral index using the
table's key collations and sort directions. Before each mutation, it re-seeks
the persistent primary tree. It repeats that seek after BEFORE triggers, since
a trigger can move the cursor or remove a target. New rows inserted by a trigger
do not enter the retained target set. Ordinary rowid tables keep their RowSet.

The common deletion path still owns OLD images, statement rollback, trigger
conflict behavior, change counters and buffered RETURNING. A declared `rowid`
column remains a real column. The placeholder in the shared trigger row layout
does not supply a hidden rowid to WITHOUT ROWID tables.

Persistent changes continue through Mako's logical cursor and transaction
session. The ephemeral index stores only temporary execution state. This change
does not add a pager, VFS or frontend commit log for Mako data.

## Regression evidence

Both new model histories failed against the previous source with the unsupported
DELETE error. They now pass composite-key selection, constraint collations,
self-referencing subqueries, trigger edits, OLD images, RETURNING and rollback.
One intermediate build failed because of missing allocator trait imports and
an incorrect `?` on a method returning `()`; those compilation errors are fixed.

Two native Mako histories cover retained-reader visibility, trigger ABORT,
savepoints, reopening and integrity. The larger history inserts 70 keys of
10,005 bytes, deletes alternating keys, rolls back, then deletes the middle of
the tree and checks forward and reverse traversal.

The SQLite differential history compares typed rows, errors, transaction state,
change counters, trigger RAISE modes, declared rowid columns and RETURNING
subqueries. Eight upstream SQL cases also cover generated/default columns and
BLOB/REAL primary keys. The old DELETE rejection case now checks successful
deletion. Other unfinished WITHOUT ROWID rejection cases remain explicit gaps.

Review then found that trigger rewriting still bound hidden `OLD.rowid` and
`NEW.rowid` references on WITHOUT ROWID tables. Four new SQL cases succeeded
where SQLite reports a missing column. Both trigger-body and WHEN-clause
rewriting now require a rowid table before binding a hidden alias. A model
history and a second SQLite differential history check all three aliases for
INSERT and DELETE, with unchanged table and audit data after refusal. Five SQL
cases cover the errors and real columns named `rowid`, `_rowid_` and `oid`.

The first qualification completed 92 model tests, 1,874 core tests and 23,412
native Turso SQL cases before this trigger fix. The driver stopped before its
Mako adapter stage. Qualification restarted after the fix.

The EXPLAIN comparison with pinned SQLite preserves the relevant order: retain
primary keys, seek and read OLD values, run BEFORE, re-seek, delete, buffer
RETURNING, then run AFTER. Results leave the buffer after the mutation loop.
The first diagnostic used a runner snapshot, which Mako does not implement, and
executed zero cases. A normal EXPLAIN query with an intentional result mismatch
then captured the rows for review. Neither diagnostic counts as a corpus pass.

The final source passes 93 logical model tests, 1,874 core tests with nine
existing ignores, and 23,417 native Turso SQL cases with 873 skips. Each Mako
engine passes 130 native SQL histories, five replica histories, seven distributed
histories, 12 SQLite differential histories and 86 shared-KV histories. Strict
Clippy passes on both engines.

The Mako corpus slice passes 374 SQL cases on each engine, plus two runner tests,
strict runner Clippy and production dependency checks. It covers the new cases,
DELETE and correlated subqueries, trigger conflict handling, multi-index DML,
RETURNING, trigger affinities and integrity checks. Snapshot-only cases retain
the runner's explicit exclusion. The full native Turso corpus uses Turso storage;
it does not substitute for the Mako results.

Five existing RETURNING cases require Turso's CLI backend and are not selected
by this Rust backend. The initial estimate of 379 included them; the recorded
selection audit identifies all five and confirms 374 applicable cases. This
checkpoint does not qualify those CLI-specific behaviors.

The selected DELETE input retains 30 unchanged cases from the original file.
`delete-all-clears-temp-table-indexes` is deferred with TEMP support still open.
`mvcc-delete-via-index-removes-checkpointed-rows` uses Turso's MVCC extension,
which does not control Mako transactions. The selection record preserves both
removed cases and their reasons. The original upstream file is unchanged and
remains in the full native Turso run. No SQLite requirement is waived.

The [895-artifact manifest](without-rowid-delete-logs.sha256) records passing
and failing runs, selected inputs, command scripts and retained database hashes.
Qualified source hashes remained unchanged. The Mako base is
`ae9b0f44085bfb131894e56addecbbf01dc3f37e` and the 25-patch Turso tree is
`f03c720a4a3f03d725d33ec760021f5fc715ee2e`. Artifacts are retained under
`/var/tmp/mako-turso-sql-build`. Mainline `origin/mako-dev` was fetched and
merged during this checkpoint; it was already an ancestor of the feature branch.

## Remaining work

UPDATE, secondary indexes and UNIQUE constraints, UPSERT/REPLACE, foreign-key
writes and some REINDEX/ALTER operations on WITHOUT ROWID tables remain
unfinished. DELETE retains explicit restrictions for foreign keys, secondary
indexes, CDC and materialized views until those operations handle primary-key
identities throughout.

Fixture import still requires rowids. Full Mako corpus coverage, TEMP/ATTACH,
SQLite file APIs, the C API and remaining recovery/sanitizer/performance gates
remain open. This checkpoint does not establish complete SQLite compatibility.

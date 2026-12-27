# WITHOUT ROWID indexes, conflict operations and foreign keys over Mako

The combined source supports secondary indexes, UNIQUE constraints, UPSERT,
REPLACE and foreign keys on WITHOUT ROWID tables. Mako stores the table and
index records and owns the transaction outcome. Turso locates rows by complete
primary keys, including affinities, collations and sort directions.

Five frontend patches retain their isolated source identities and regression
results. The complete Mako qualification applies to the final combined source.

## Frontend evidence

The [secondary-index record](without-rowid-secondary-indexes.md) covers complete
index locators, schema changes, constraint order and stored-order input affinity.
Its exact tree passes 101 models, 1,874 core tests and 23,484 native SQL cases.
The [UPSERT record](without-rowid-upsert.md) covers target resolution, complete
key changes, trigger re-seeks, corruption checks and statement rollback. Its
exact tree passes 105 models, 1,874 core tests and 23,519 native SQL cases.

REPLACE adds 30 SQL cases for primary and secondary conflicts, multiple
conflicting rows, partial and expression indexes, constraint priority, typed
keys, generated columns, triggers, UPDATE FROM, savepoints and RETURNING.
The initial sixteen cases all failed with the unsupported-operation error.
Its isolated tree, `b6aabd29ada86d2d44d85c60ec5ac58a0f4d1aab`, passes 109 logical
models, 1,874 core tests with nine existing ignores, and 23,549 native SQL cases
with 873 existing skips.

Two model failures refined mutation order. A payload-only UPDATE unnecessarily
deleted its primary row. A secondary REPLACE conflict deleted its conflicting
index entry too early. The latter now removes other index entries, deletes the
primary row, and removes the positioned conflicting index entry, matching
SQLite. Primary-key conflicts remove all secondary entries before the primary
row. Models record operations and tree identities to check these sequences.
Default-disabled REPLACE delete triggers remain unchanged.

The foreign-key patch adds 83 SQL cases and six models. It supports composite
primary and secondary parent keys, permuted parent columns, declared rowid
names, collations, self references, all five actions, deferred checks,
savepoints and failed-commit repair. Parent and child probes use complete keys
and preserve the declaration order separately from index order.

DROP TABLE executes an implicit DELETE that suppresses the target's user
triggers while retaining child actions and triggers. It removes each parent
row and its indexes before running those actions. Rollback restores the catalog,
rows and indexes. Tests cover missing parents, cycles and trigger-visible
counts. A subsequent correction, described below, fixes publication of the
implicit deletion's change counters. REPLACE rechecks constraints after foreign-key actions
and rolls back trigger effects when a recreated conflicting row causes failure.

SQLite EXPLAIN comparison exposed a primary insertion-order defect when a
UNIQUE constraint preceded the primary key. A model reproduced it across INSERT,
UPDATE, UPSERT and REPLACE. New records now follow the primary key's constraint
position; old record deletions still precede new insertions. Four final EXPLAIN
pairs check parent and child mutation order for DELETE, UPDATE, REPLACE and
DROP. Captures use intentional output mismatches to obtain bytecode and are
not counted as execution tests.

The first combined Mako run stopped at REINDEX: a one-column uniqueness
comparison used metadata for the full three-column secondary record. Four
smaller SQL cases reproduced the panic. Sorter comparison now uses metadata for
only the compared prefix. Both the failed native run and reduced failures are
retained. Its backend results are not a passing checkpoint.

The isolated foreign-key source includes this sorter fix. It passes 115 logical
models, 1,874 core tests with nine existing ignores, and 23,636 native SQL cases
with 873 existing skips. Its 87 focused SQL cases pass. The tree is
`0a4bccf3b87fde0b39511cda3a5100b2bef67a29`.

The focused Mako run then passes all fourteen added native histories, including
the REINDEX regression, but stops on a SQLite differential mismatch after DROP:
`changes()` retains a previous count of one instead of reporting two deleted
parents. Eighteen reduced SQL cases cover empty and nonempty parents, deferred
child deletion, the connection-wide deferred guard and foreign-key configuration.
Fourteen fail on the isolated foreign-key source.

The correction uses the same implicit DELETE for a deferred child when the
connection has outstanding violations. Its direct change counts transfer to the
enclosing DROP and publish only when that statement succeeds. A rejected DROP
therefore does not add the discarded parent rows to total_changes(). The guard
can skip deletion entirely, preserving the preceding count, while deletion of
an empty referenced table sets changes() to zero. Completed child actions retain
their own counter rules.

Models expose premature publication on a failed NO ACTION drop and a catalog
row incorrectly included in the inherited count. Publication now uses the saved
user-row counts, separately from later catalog edits. The final model also
covers RESTRICT, autocommit deferred failure, retained readers and rollback.
Autocommit deferred failure now resets changes() before logical rollback
invalidates the writer; an ordinary DELETE control checks the same boundary. One additional differential history compares those failures and
the deferred guard with SQLite. The corrected frontend passes 116 logical
models, 1,874 core tests with nine existing ignores and 23,654 native SQL cases
with 873 existing skips; 101 focused SQL cases pass. Its exact tree is
`afbbe582e4f83c982158afd6fca2ec47bb5b0f15`. The final EXPLAIN review preserves the parent and
child mutation order; the model checks counter publication at completion.

## Mako evidence

Both Mako engines pass 147 native SQL histories, five replica histories, seven
distributed histories, 25 SQLite differential histories and 86 shared-KV
histories. Strict Clippy passes. Rocks' final lint check found three redundant
borrows in two test bodies. Both affected histories and strict Clippy pass after
that test-only correction. The manifest preserves the earlier complete gates,
the exact three-borrow delta and the focused rerun; all other compiled source
hashes stayed unchanged.

The first Masstree run stopped at integrity_check after sixteen REPLACE variants.
A scan filled its leaf-observation buffer before its row buffer and returned a
capacity error. A 128-key storage regression reproduces the error with deep
key prefixes. Native scans now return the fully observed rows as a short page;
the next page resumes after the last key. The initial buffer covers both
boundary paths. This preserves every observation needed to reject phantoms.
Tests cover both directions, 1,024-byte keys, several page sizes, phantoms in
three portions of the range, unrelated writes, checkpoints and exported reads.
The independent Masstree transaction components pass 83 tests and strict Clippy.
The failed SQL history passes, and Masstree reruns the complete adapter and
corpus gates on the corrected source. Rocks SQL's normal dependency graph
excludes the changed Masstree packages, and its qualified sources remain unchanged.

Fourteen added native histories cover retained
readers, schema and constraint rollback, typed keys, reopened index ordering,
and 70 primary keys of more than 10,000 bytes across index splits and rebalancing.
Ten added differential histories compare SQLite errors, transaction state,
constraint priority, trigger images, RETURNING and change counters.

Both engines qualify the corrected selection of 1,955 SQL cases from 67 files.
The original Rocks corpus passed those cases and failed four mistakenly included
cases. Two require TEMP/ATTACH, which remain required follow-up work. A third requires
the unfinished WAL-checkpoint mapping. The fourth expects Turso's native MVCC
journal mode, an extension outside SQLite compatibility.
The original failed gate is retained. A source and per-case audit accounts for
all results, and all 466 cases in the three corrected fixture files pass a focused
Rocks rerun. Masstree runs the complete corrected selection. No compiled source
changed for the selection correction.

Both engines pass two corpus-runner tests, strict runner Clippy and production
dependency checks. The selection retains 29 TEMP/ATTACH deferrals, five existing
CLI-only RETURNING cases, six CLI-only physical dbpage cases, one required WAL-checkpoint deferral, the native MVCC
extension exclusion and one custom-type extension skip. Snapshot-only cases
retain the runner's explicit exclusion. Original upstream files remain unchanged.
Required SQLite gaps still prevent a full-compatibility claim.

The [5662-artifact manifest](without-rowid-dml-logs.sha256) retains the five
isolated frontend records, failing and passing runs, packaged patches, source
and binary hashes, per-file counts, EXPLAIN reviews, commands and retained
database hashes, including the failed Masstree history and native archive.
The final record freezes 169 source hashes for the
Masstree rerun and checks the unchanged earlier Rocks source separately. The Mako base is `e1b5724671f2db07d0f616ae97bca7b02679abaf` and the
31-patch frontend tree is `afbbe582e4f83c982158afd6fca2ec47bb5b0f15`.
Artifacts remain under `/var/tmp/mako-turso-sql-build`.

## Remaining work

Recursive-trigger configuration, suppression during foreign-key cycles and
enabled REPLACE delete-trigger behavior remain unfinished. CDC, materialized views and custom index methods retain
their restrictions. Multi-index OR/AND optimization remains disabled for these
tables; ordinary table and index plans work.

SQLite fixture import still requires rowids. Full Mako corpus coverage,
TEMP/ATTACH, file APIs, the C API and remaining recovery, sanitizer and
performance gates remain open. This checkpoint does not establish complete
SQLite compatibility.

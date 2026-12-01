# UPDATE with primary-key row identities

The previous frontend rejected every UPDATE on a WITHOUT ROWID table. UPDATE
now retains the original composite keys before changing rows. The temporary
table stores key columns followed by UPDATE FROM values. Repeated matches for
one target key replace its temporary values, so the mutation runs once for that
key. Primary-key collations and sort directions determine target identity.

The emitter re-seeks the original key before mutation, after BEFORE triggers,
and after constraint probes. It applies affinities in stored column order and
checks primary-key conflicts before replacing the row. The existing statement
and savepoint machinery owns rollback. Persistent writes still use Mako's
transactional logical cursors.

## Regression evidence

Fourteen new SQL cases failed on the previous source with the unsupported
UPDATE error. They cover changing composite keys, NUMERIC and text affinity,
collation-equivalent keys, UPDATE FROM, duplicate matches, empty updates,
generated/default columns, declared rowid names, trigger images and rollback.

The first implementation returned NULL for declared columns named `rowid`,
`_rowid_` and `oid` after a key change with a BEFORE trigger. Its RETURNING
cache referred to the temporary target table. The cache now refers to the
actual target row. A broader run then found two existing generated-column
expression-index tests returning NULL for expressions over the new row.
RETURNING now clears the target's old index-scan metadata, so these expressions
use the new row values.

The final frontend source passes 95 model tests, 1,874 core tests with nine
existing ignores, and 23,431 native Turso SQL cases with 873 skips. Three focused
expression-index regressions also pass. These checks ran in an isolated Turso
checkout while DELETE qualification continued. The packaged 26-patch source
has the same tree and all thirteen changed-file hashes:
`9e2863af40828296a796cd1d3c2fe6d623a3735b`.

Two native Mako histories cover retained readers, statement/savepoint undo,
trigger row images, change counters, and 70 primary keys of 10,005 bytes.
Two new differential histories compare typed values, transaction state,
twenty combinations of declared and statement conflict policies, trigger RAISE
modes and UPDATE FROM. The existing hidden-rowid comparison also checks UPDATE
OLD/NEW references. A preliminary candidate passed these focused tests on both
engines. A later concurrent run failed at listener setup before executing SQL;
the fixture probe had raced another test for the same port. Final Mako runs are
serialized and use the packaged source above.

An EXPLAIN diagnostic compares the qualified Turso frontend with pinned SQLite.
Both retain original keys, form OLD/NEW values, run BEFORE, re-seek, check
constraints, replace the row, buffer RETURNING and run AFTER. Returned rows
leave the buffer after the loop. Turso skips the conflict probe when old and
new keys compare equal; SQLite probes and accepts the original row. Both checks
use the primary-key collations. The diagnostic uses native Turso code generation
and an intentional result mismatch to capture instructions. It is not counted
as a Mako execution test or corpus pass.

The first full Mako corpus run passed 699 cases and failed the unchanged
`update-from-left-join-source-graph` case. After an unmatched outer-join row, a
later matching row still read as NULL. Mako's logical cursor now clears its
null-row flag when it seeks, rewinds or moves to the last row, matching native
Turso's cursor contract. Ordinary column reads preserve the flag. A logical model
reproduced the failure, and new native and differential histories cover direct
and indexed joins, UPDATE FROM and savepoint undo. Final qualification uses the
corrected Mako adapter with the same packaged Turso frontend tree.

The final source passes both Mako engines' adapter suites. Each engine runs
133 native SQL histories, five replica histories, seven distributed histories,
15 SQLite differential histories and 86 shared-KV histories. Strict Clippy passes.

Each engine also passes 700 selected SQL cases, two corpus-runner tests, strict
runner Clippy and the production dependency check. The selection includes 167
unchanged UPDATE FROM cases and 26 unchanged generated-column UPDATE cases.
Four UPDATE FROM cases require ATTACH and remain deferred. Five existing
RETURNING cases require the CLI backend and are not selected by the Rust backend.
Snapshot-only cases retain the runner's explicit exclusion. The original upstream
files remain unchanged and run in the native Turso corpus where applicable.
No SQLite requirement is waived by this selection.

The [2336-artifact manifest](without-rowid-update-logs.sha256) retains passing
and failing runs, input and binary hashes, selected cases, commands, the EXPLAIN
review and hashes of the retained Mako databases. All 100 recorded source hashes
remained unchanged. The Mako base is `7be5686f44720c540eb66dabd8dcd0450f1d16c5` and the
26-patch Turso tree is `9e2863af40828296a796cd1d3c2fe6d623a3735b`.
Artifacts remain under `/var/tmp/mako-turso-sql-build`. Mainline
`origin/mako-dev` was fetched and merged during this checkpoint; it was already
an ancestor of the feature branch.

## Remaining work

Secondary indexes and UNIQUE constraints, UPSERT/REPLACE, foreign-key writes,
and some REINDEX/ALTER operations on WITHOUT ROWID tables remain unfinished.
UPDATE keeps explicit restrictions for those indexes, enabled foreign keys,
REPLACE, CDC and materialized views.

Fixture import still requires rowids. Full Mako corpus coverage, TEMP/ATTACH,
SQLite file APIs, the C API and remaining recovery/sanitizer/performance gates
remain open. This checkpoint does not establish complete SQLite compatibility.

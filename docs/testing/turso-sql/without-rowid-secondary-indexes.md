# Secondary indexes with primary-key row identities

`WITHOUT ROWID` tables now support secondary indexes and UNIQUE constraints.
An index record contains its declared fields followed by the primary-key fields
needed to identify its table row. The declared fields alone determine a UNIQUE
conflict. Columns with different collations remain distinct stored fields.

Reads use the complete primary key when an index does not cover the query.
INSERT, UPDATE and DELETE maintain complete index records. REINDEX, index
creation, integrity checks, column renames and column removal use the same
metadata. These operations continue through Mako's logical cursors and shared
transaction sessions.

The primary tree occupies its automatic index's position in SQLite's constraint
order. Duplicate UNIQUE/PRIMARY KEY declarations retain SQLite's first sort
direction and inherited conflict policy. Reopening preserves the order of
explicit and automatic constraints. A secondary entry that points to a missing
primary row returns `SQLITE_CORRUPT`.

## Regression evidence

Fifty-three new SQL cases cover index records, mixed collations, partial and
expression indexes, schema changes, constraint ordering, duplicate constraints,
index metadata and input affinities. Two previous rejection cases now check
successful secondary-index operations.

Focused failures exposed auxiliary-column lookup bounds, a deletion check that
incorrectly required integer rowids, stale auxiliary metadata after schema
changes, and skipped row rewriting during DROP COLUMN. Tests also exposed lost
constraint metadata when duplicate declarations merged and a different conflict
order after reopening. Each correction has a retained failing run.

An UPSERT probe exposed a shared input-conversion error: affinities followed
declaration order while registers followed primary-key storage order. Ordinary
INSERT could change a text key from `'001'` to `'1'`, fail a valid CHECK, or pass
incorrect types to a BEFORE trigger. Four new cases failed before the fix.
Conversion now follows stored column order before constraints and triggers.

The final isolated frontend passes 101 logical-storage model tests, 1,874 core
tests with nine existing ignores, and 23,484 native Turso SQL cases with 873
skips. Its tree is `6f441ce4465d2540917a2e76033a7b21e2bf8bbd`; all fifty changed
file hashes are recorded. These native Turso results do not substitute for
Mako execution tests.

EXPLAIN comparisons with pinned SQLite check INSERT and UPDATE constraint
order and the sequence of index and primary-tree writes. Both UPDATE programs
remove every old secondary record and the old primary record before inserting
new records. For a DELETE that materializes target keys, both remove secondary
records before the primary row and then buffer RETURNING. SQLite's simpler
one-pass DELETE removes its active iteration index last; Turso retains keys
first, so no index is being traversed during those writes. The diagnostics use
intentional result mismatches to capture bytecode and are not corpus passes.

The [combined Mako checkpoint](without-rowid-dml.md) applies this patch together
with the subsequent frontend patches. Its final combined tree passes both
engines' complete suites and 1,955 selected SQL cases per engine. Those backend
results belong to the combined source. This document's frontend counts and tree
identify the isolated intermediate source.

## Remaining work

The combined checkpoint adds UPSERT, REPLACE and foreign-key writes after this
isolated frontend source, including fixes for primary insertion order and
unique-index sorter comparisons. CDC, materialized views and custom index methods also keep
their restrictions. The optimizer uses ordinary index or table plans for these
tables; its multi-index OR/AND optimization remains disabled for them.

SQLite fixture import still requires rowids. Full Mako corpus coverage,
TEMP/ATTACH, file APIs, the C API and remaining recovery, sanitizer and
performance gates remain open. This checkpoint does not establish complete
SQLite compatibility.

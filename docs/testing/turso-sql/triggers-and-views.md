# Recursive triggers and writable views

This checkpoint combines three independently qualified Turso changes above
Mako's existing logical cursor and transaction contracts. User rows, indexes
and catalog definitions remain Mako objects. View row images are ephemeral
execution records; a view never opens a persistent root-zero cursor.

`PRAGMA recursive_triggers` changes when its setter executes and expires prepared
programs. Recursive calls use iterative executor frames, preserve suspended I/O,
and enforce SQLite's depth limit. REPLACE fires conflicting-row DELETE triggers
only when recursion is enabled. Statement errors release cursor restrictions
and publish only completed trigger-body change counts.

Rowid-changing UPDATE deletes the old primary entry before inserting replacement
index entries. Unchanged-rowid updates retain their existing primary row.
Native Turso MVCC keeps its version bookkeeping behind its own storage mode.

Ordinary views accept INSERT, UPDATE, UPDATE FROM and DELETE through matching
INSTEAD OF triggers. Multi-row inputs and OLD images are captured before trigger
execution. UPDATE FROM retains duplicate join matches. OLD/NEW expose the view's
declared columns. RETURNING reads those images, and outer writes contribute zero
to changes(). Nested writes use existing statement and savepoint undo.

DROP VIEW removes its own and targeting temporary triggers. A column rename
fails before effects if it would invalidate a view trigger's OLD/NEW columns.
Explicit view columns and SELECT aliases preserve names across a valid rename.
Qualified expression errors follow SQLite, while a dialect method preserves
PostgreSQL's existing missing-table diagnostic and SQLSTATE.

## Frontend evidence

| Change | Tree | Logical models | Core cases | Native SQL cases |
| --- | --- | ---: | ---: | ---: |
| Recursive triggers | `fdee70182859172df4d1522e07d6f99f3eadd7ad` | 122 | 1874 | 23732 |
| Rowid UPDATE ordering | `003743f525431848b457df32ca7ef87ee83bf808` | 123 | 1874 | 23732 |
| Writable views | `6b39ea7c950f4ca3c247b07c5c9238b43890d65d` | 128 | 1874 | 23823 |

Each native corpus retains 873 skips and each core suite retains nine ignored
cases. These are intermediate frontend records; Mako results belong to the
final combined source. The UPDATE ordering checkpoint also passes 124 selected
native integration cases with one pre-existing ignored MVCC allocator case.
The view checkpoint passes 75 affected PostgreSQL cases unchanged.

The writable-view patch adds 86 SQL cases and five separate qualified-column
error controls. Five logical models cover statement and savepoint undo,
prepared-schema reuse, pending storage reset/drop/interrupt, and volatile
predicate callback order compared with SQLite. Eight EXPLAIN pairs match
persistent trigger mutation order. View outputs and input rowids are checked
against the pinned SQLite oracle, including cases where UPDATE and UPDATE FROM
apply different input rules.

The first full view corpus passed 23,802 cases and failed sixteen old diagnostic
expectations. The five independent ordinary SQL controls fail on the preceding
qualified frontend and establish SQLite's actual diagnostic. Only default
SQLite expectations change; PostgreSQL expectations and SQLSTATEs remain intact.
The corrected corpus passes all 23,823 cases. Failed runs remain in the evidence.

## Mako qualification

Mako qualification is incomplete. RocksDB passes 156 native SQL histories,
five replication histories and seven distributed histories. Seventeen
SQLite differential histories complete before
`view_trigger_schema_changes_and_correlated_filters_match_sqlite` fails.
The failure compares `sqlite_schema.sql`: Turso reconstructs CREATE statements
with its formatter, while SQLite preserves the original statement's text.
For example, `CREATE TABLE audit(k,n)` becomes `CREATE TABLE audit (k, n)`.

The failure remains a required compatibility fix. The test and its expected
SQLite result are unchanged. Remaining RocksDB adapter checks, its selected
corpus run and all Masstree checks have not run for this combined source.
The passing frontend suites do not prove that this Mako gate is complete.

The [753-artifact manifest](triggers-and-views-incomplete-logs.sha256) retains
source identities, qualified frontend runs, the partial Mako run, failed
SQLite comparison and its database. Artifacts remain under
`/var/tmp/mako-turso-sql-build`. The Mako base is
`61f0d7dcc7a629117ad7aa36dd58e578801bf546`; the final Turso tree is
`6b39ea7c950f4ca3c247b07c5c9238b43890d65d`. Mainline was fetched and merged
again without a new upstream change.

Repair stored schema text, then qualify the combined implementation on both
engines. TEMP lifecycle and pragma changes are being qualified in separate
frontend checkouts and are not part of this root checkpoint.

The planned backend selection contains 2,336 cases from 87 files. It extends
the corrected WITHOUT ROWID and recursive-trigger selections with 138 view,
trigger/schema and qualified-column cases. It explicitly retains 81 required
TEMP/ATTACH deferrals across those selections, the required WAL-checkpoint
mapping, CLI-only cases and extension exclusions. Full SQLite compatibility
remains incomplete until required storage and application API gaps pass.

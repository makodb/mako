# UPSERT with complete primary-key conflict targets

UPSERT now supports primary and secondary conflicts on `WITHOUT ROWID` tables.
A secondary conflict captures the complete primary key and checks that its table
row exists before running DO UPDATE. A missing row returns `SQLITE_CORRUPT`.
Target resolution follows SQLite's constraint order and collation rules.

DO UPDATE retains and re-seeks the original key around BEFORE triggers. It
updates every affected secondary locator when the primary key changes. All old
index records are removed before the old primary row and before any new records
are inserted. If no primary-key column is assigned, it overwrites the primary
row after updating the affected indexes. Statement rollback restores changes
from earlier input rows while preserving earlier statements in the transaction.

## Regression evidence

Thirty-five new SQL cases cover primary and secondary targets, multiple clauses,
partial and expression indexes, typed keys, generated columns, trigger images,
RETURNING, savepoints, hidden rowid names, self INSERT SELECT and conflict modes.
The initial fifteen cases all failed against the previous source. The ordinary
rowid-table control also exposed incorrect resolution of declared rowid names.

Additional failures exposed silent acceptance or panics for hidden rowid names
in SET clauses. Resolution now accepts declared names and rejects hidden aliases
on WITHOUT ROWID tables. A model exposed a missing corruption check when a
secondary entry had no primary row. Another model caught an unnecessary primary
row deletion for an unchanged key; EXPLAIN confirms the corrected write order.
The input-affinity defect found during this work is fixed in the preceding
secondary-index checkpoint and has its own failing ordinary-INSERT regressions.

The final frontend passes 105 logical-storage models, 1,874 core cases with nine
existing ignores, and 23,519 native Turso SQL cases with 873 skips. The exact
source tree is `65a6e9bcd7538a9175fc8587f87e66954619525c`.
All nine changed-file hashes and the qualified SQL runner hash are recorded.

EXPLAIN comparisons with pinned SQLite cover primary and secondary targets,
constraint priority, missing-primary corruption checks, complete-key movement
and payload-only updates. Both remove old index entries before inserting new
records. A payload-only update overwrites the primary row without deleting it.
These captures use native Turso code generation and intentional result
mismatches. They are diagnostics, not Mako execution or corpus passes.

The [combined Mako checkpoint](without-rowid-dml.md) applies this patch together
with the subsequent frontend patches. Its final combined tree passes both
engines' complete suites and 1,955 selected SQL cases per engine. Those backend
results belong to the combined source. This document's frontend counts and tree
identify the isolated intermediate source.

## Remaining work

The combined checkpoint adds REPLACE and foreign-key writes after this isolated
frontend source, including fixes for primary insertion order and unique-index
sorter comparisons. CDC, materialized views and custom index methods retain their
restrictions. Recursive trigger configuration is also still missing upstream.
SQLite fixture import requires rowids. Full Mako corpus coverage, TEMP/ATTACH,
file APIs, the C API and remaining recovery, sanitizer and performance gates
remain open. This checkpoint does not establish complete SQLite compatibility.

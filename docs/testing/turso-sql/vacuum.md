# Logical vacuum rebuild

The storage package now provides `Tree::rebuild` and `Database::vacuum`.
These operations run inside the caller's transaction. They do not start a
Mako node, complete a transaction, or use a SQLite pager.

Rebuild validates the old tree, chooses a balanced shape from its record count,
and copies records in order into a new generation. Copying retains traversal
stacks and one record at a time. Validation uses the existing integrity
checker's bounded bookkeeping. Catalog, table and index identities stay fixed;
record keys and values, including chunked payloads, are preserved. The old
generation enters the existing transactional GC queue and remains available to
retained views.

Database vacuum validates the complete supplied schema and rebuilds all live
trees under one undo mark. It changes page geometry and auto-vacuum policy,
then recomputes used allocation with no free units. Format changes, rebuilt
trees and retirement records roll back together. Cookies remain unchanged at
this layer; SQL must advance the schema version and invalidate prepared plans.

The operation accepts an effective page size from SQL. SQL must enforce the
WAL and memory-database rules and retain pending connection settings. Vacuum
can raise the logical page count beyond the connection's previous page ceiling
when geometry changes. Ordinary KV write budgets still apply. It never splits
one SQL operation into independently committed batches.

## Qualification

All 76 storage integration tests and two unit tests pass. The integration suite
takes 21.16 seconds after compilation. Ten new integration tests cover:

- Balanced occupancy across leaf and internal-node boundaries, actual node
  compaction, and subsequent insert/delete operations.
- Catalog and table identities, control metadata, custom index ordering and
  external keys and values larger than a payload chunk.
- Retained views, transactional GC, outer rollback and stale page ceilings.
- All nine auto-vacuum transitions, changed geometry and complete-schema checks.
- Failure at every write in both a tree rebuild and a database vacuum, including
  preservation of both operation and cleanup errors.

The shape unit test checks small cardinalities and capacity boundaries through
the full u64 range. The source checker and an independent test parser verify
ordering, occupancy, ownership, reachability and allocation accounting.

The first baseline failed to compile because a local test helper was missing.
The corrected baseline reached six failures for the unimplemented operation.
After implementation, the full suite passed. Strict Clippy then found a modulo
expression in the shape test. Its correction passes Clippy and both unit tests;
the source audit confirms that production code and the 76 passing integration
tests are unchanged, so that full run is reused.

`sql-vacuum-oracle-01.json` records 28 histories against pinned SQLite 3.50.4.
They cover format transitions, attachments, metadata, active statements,
explicit transactions, readonly/query-only admission, empty databases and
page ceilings. In particular, pending page-size and auto-vacuum requests affect
subsequent vacuum operations on other attached databases. Active statements
prevent vacuum; a prepared but unstepped statement does not. The public
[SQLite VACUUM documentation](https://www.sqlite.org/lang_vacuum.html) describes
the rebuild and page-size restrictions; the pinned executable supplies the
detailed observations used for frontend integration.

The [evidence manifest](vacuum-logs.sha256) covers the source, oracle probe,
observations, test logs and qualification record. Mainline was fetched and
`5f36c3724663a60540a3df29ffc55f6249da082b` was already an ancestor.

## Remaining integration

SQL `VACUUM` still reaches the native-storage guard. The next change must add
logical dispatch, connection-wide pending settings, admission and schema
invalidation, then exercise rollback, cancellation, retained readers and
uncertain completion through the production adapter model. Native persistence
and recovery checks follow that integration. `VACUUM INTO` and full SQLite
compatibility remain open. The existing 262,144-reference integrity budget and
32 MiB KV transaction budget also remain limits; this checkpoint does not
establish unbounded vacuum support or physical erasure of retained history.

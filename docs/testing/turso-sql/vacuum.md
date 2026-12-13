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

## SQL integration

Patch 0136 reconstructs frontend tree
`eeba13a088dd74c7e91aeb77c08645453a821ebb`. The source audit verifies that the
tested frontend and adapter files match the installed patch series.

The frontend now sends in-place `VACUUM` to the logical catalog in the original
admitted writer. Transaction and active-statement errors precede write
admission. The selected catalog includes attached databases; `temp` is a no-op.
Pending page-size and auto-vacuum requests remain connection-wide. WAL preserves
page geometry, while rollback policy permits a transactional geometry change.
The schema cookie advances and prepared statements reload the schema. Public
format caches change only after a known successful completion.

Index descriptors come from the resolved schema during preparation. Looking
them up from the raw schema at execution initially failed for a registered
custom collation. A model regression reproduced that error. The corrected
operation retains the resolved descriptors, including after schema reprepare.
An interrupt injected after the table rebuild but during index validation
rolls back the private changes and preserves the earlier format and schema.
The storage wrapper polls external interruption and query deadlines without
allowing cancellation to prevent rollback cleanup.

The production adapter passes all 23 model tests in 0.34 seconds after
compilation. Five new tests cover admission, active readers and schema retries,
deferred requests across attachments, cancellation and lost commit replies.
An uncertain completion fences the original connection and resolves the same
transaction; it does not replay the SQL.

Fourteen SQL cases pass on pinned SQLite and the production adapter model.
They cover ordinary and WITHOUT ROWID tables, indexes, triggers, views,
AUTOINCREMENT metadata, empty catalogs, query-only access and all nine
auto-vacuum transitions. Together with earlier pragma and smoke files, all
35 cases pass through the adapter in 0.37 seconds. Strict adapter Clippy passes.
Three frontend tests additionally cover resumable rebuild and commit, reset
or drop during suspended work, and callback failure preserving data and schema.
The full selected frontend suite passes all 254 logical tests in 37.00 seconds,
and all 1,900 core tests pass with nine existing ignores.

Four fresh native histories pass, two on each engine. WAL checks preserve an
older reader across compaction, rebuild attached catalogs and reopen the data.
Rollback-policy checks change page size, raise the page ceiling when necessary,
switch auto-vacuum modes and reopen the data. Their combined test execution is
8.93 seconds after a 52.77-second build. These targeted checks do not resolve
the older frozen native completion failures recorded elsewhere in the plan.

The retained preparation failures include an incorrect test API call, the
unimplemented frontend baseline, and the unresolved custom-collation failure.
An initial frontend build used the wrong working directory and missed its
Cargo configuration. It was stopped; the corrected command runs from the
frontend directory and reuses the configured cache.

## Callback and failure semantics

Patch 0137 reconstructs frontend tree
`65149b398d2826bcf44665a6b192fe2ec4fcea05`. All 1,900 core tests and strict
adapter lint pass. The evidence manifest retains the earlier source as
immutable snapshots alongside this correction.

The subsequent lifecycle correction polls the connection progress handler
during validation and copying. A separate work counter survives I/O yields;
it does not change VM instruction metrics. A nonzero callback result aborts
the original writer. The adapter model confirms that cancellation preserves
rows, schema, cached format and change counters, and permits a later vacuum.
A second case allows the callbacks to continue through successful completion.
Both cases failed before the correction because the bulk operation never
invoked their handlers. All 25 adapter model tests now pass in 0.72 seconds.

Callbacks observe the internal vacuum transaction through `get_autocommit`,
matching the pinned SQLite probe. A guard restores the outer statement's
autocommit state before I/O suspension or error cleanup. The frontend model
interrupts on the second storage poll across an I/O yield and verifies rollback
and subsequent reuse. All 255 selected frontend logical tests pass. Callback
inspection of autocommit and total-change counters is covered; callbacks must
not prepare or step SQL or modify the invoking connection, as required by
[SQLite's callback contract](https://www.sqlite.org/c3ref/progress_handler.html).

The backend now reports source admission before validation and rebuilding.
At that point, WAL consumes the pending page-size request, including when a
later comparison interrupts the rebuild. Query-only rejection also consumes
it; SQLite reports that error after opening its source transaction. Explicit
transactions and active statements reject the operation earlier and preserve
the request. The initial oracle assertion expected query-only rejection to
preserve it. The observed result corrected that expectation before the adapter
change. The final probe records all four failure paths, a successful control,
and progress cancellation against pinned SQLite 3.50.4.

Two native regressions fail before the correction, reporting a subsequent
512-byte page size where SQLite retains 4096. The corrected tests pass on
RocksDB and Masstree, each with a paired transaction or active-statement control.
All four histories verify unchanged rows and schema after failure, the next
rollback-policy vacuum's page size, indexed reads and integrity. This scope
does not resolve earlier frozen native recovery failures.

## Remaining work

Logical `VACUUM INTO` and full SQLite compatibility remain open. The existing
262,144-reference integrity budget and 32 MiB KV transaction budget remain
limits. This checkpoint does not establish unbounded vacuum support or
physical erasure of retained history.

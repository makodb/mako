# Transactional catalog transfer

The logical storage contract can export catalog metadata and replace a catalog
from stored records. This is the storage prerequisite for online backup and
deserialization. The five backup functions and `sqlite3_deserialize` remain
unimplemented.

Metadata export enumerates live root IDs, kinds and record counts directly from
KV metadata. It reads format fields and SQL cookies from the same view. It does
not parse schema SQL or resolve collations. Raw streams take the stored tree kind
and bind their read stamp when opened. Changing the transaction before the first
record fails instead of silently starting the stream in another view.

Replacement bulk-builds balanced trees in supplied record order, retaining root
IDs, schema records, rowids and index payloads. It does not invoke SQL functions,
collations or triggers. One undo mark covers all live roots, cookies and format
metadata. Source errors, destination write failures and capacity rejection restore
the prior private image. Old generations remain available to retained readers.
The destination keeps its journal policy and monotone root allocator. Its format
cache changes only after a known commit; uncertain completion fences the original
connection and retains the original transaction identity.

The embedding owns admission and completion. It must begin the source provider
transaction before metadata export and keep that view through its streams. It
must exclusively own the destination connection, acquire writer admission and
commit or roll back before using SQL or old cursors. It also owns destination
schema invalidation, schema-cookie selection and page-size compatibility. Calling
SQL COMMIT does not finish a transaction opened only through the provider API.

Seven adapter tests use the production SQL adapter and `MemoryBackend`. They
cover replacement and schema refresh, retained readers, large records, WITHOUT
ROWID tables, rollback, source failure, readonly admission, encoding metadata,
lost commit replies, absent custom collations and a concurrent source writer.
The stream-view regression fails without binding the opening stamp and passes
with it. Earlier attempts retained a forbidden unsafe test declaration and a
test that mixed SQL and direct-provider transaction ownership; those results are
not the qualifying before/fix comparison.

The storage tests additionally inject failure at every destination write, reject
short or long sources, preserve old roots through collection, enumerate metadata
across scan pages and reject invalid or missing root identities without writes.
The default adapter mock commands now include library unit tests. This caught a
stale C API fixture using the previous format-4 header; the fixture now supplies
the current format-5 header. Production decoding remains unchanged.

The next step is the backup lifecycle, including bounded steps, destination
ownership, source-change handling, cleanup and error propagation. A retained
source view across all steps is insufficient: SQLite releases source locks
between steps and distinguishes updates from the source connection from external
updates. See the [SQLite backup contract](https://www.sqlite.org/c3ref/backup_finish.html).
Deserialization must disconnect the selected connection from its original
database and open a private image. Replacing the original shared Mako catalog
would violate the [deserialization contract](https://www.sqlite.org/c3ref/deserialize.html).

Allocation-failure coverage, incremental transfer, native integration and full
SQLite compatibility remain open. This change does not introduce a pager as
authoritative Mako storage or a second transaction manager.

The final component run passes seven import/export unit tests, 45 SQL adapter
model tests, four C API unit tests, 15 C API model tests, 83 storage integration
tests and two storage unit tests. Strict owned-code lint passes. The source
guard stayed unchanged throughout the run. Patch 0142 contains the frontend
contract and reconstructs the installed source. Native checks are deferred until
the backup lifecycle consumes this contract; no native qualification is claimed
for this checkpoint. Mainline `5f36c3724663a60540a3df29ffc55f6249da082b` remains an
ancestor of the feature branch.

[Evidence hashes](catalog-transfer-logs.sha256) identify the component run, the
before/fix regression, retained setup failures and patch reconstruction.

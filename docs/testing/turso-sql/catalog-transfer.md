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

The storage importer now also exposes `Tree::begin_replace_records` and
`Database::begin_replace_contents`. Their writers accept records across calls,
retain the unfinished tree path and keep a private undo mark until completion.
Each batch stages payloads and completed nodes. Cancellation, short or excess
input, an unexpected tree or a destination failure restores the previous image,
including trees completed in earlier batches. The caller must finish or cancel
the writer, or roll back its transaction, before publishing or using the
destination. Dropping the storage writer alone cannot undo its borrowed store.
The existing whole-catalog importer uses this same implementation.

Six new storage tests cover resumed construction across tree heights, retained
readers, cancellation, tree order, record counts and failed cleanup. Existing
failure injection covers every destination write through the new implementation.
The first new test run supplied the wrong expected tree kind to integrity
checking; the corrected fixture and all four tree-writer tests pass. Both catalog
writer tests and the six existing import/export tests pass. The component run
`sql-record-writer-components-01` passes 172 tests and strict owned SQL, C API and
storage lint in 74.23 seconds. This includes the ten unintegrated backup API tests;
it does not qualify that API as complete. The installed frontend still contains
its backup draft over the maintained 142-patch series.

`Session::catalog_snapshot` now returns an identity for a confirmed catalog base
without retaining a reader lease. Equality applies within one backend and scope;
private effects and inherited overlays are excluded. The native provider checks
every original participant and returns its process incarnation, storage epoch
and captured generation. The identity can survive transaction completion, but
it never authorizes a read. The model implements the same interface. The staged
session forwards it without including staged writes.

The first native attempt incorrectly used the capture-only Check operation after
confirmation. A separate Snapshot operation now reads the confirmed base under
its original authority. A restart regression then demonstrated that storage epoch
and generation alone can repeat; a fresh per-store incarnation prevents that
collision. Both failed histories are preserved in verified lossless archives
under their original run directories. They have not been reopened or replayed.
`sql-snapshot-identity-model-02` passes 28 focused KV, SQL and protocol tests plus
strict KV lint. `sql-catalog-snapshot-native-05` passes two fresh RocksDB histories
for unchanged and changed images, reader exclusion after completion, authority
loss and distinct identity after participant restart. These checks qualify this
contract, not the unfinished backup API.

The next step is to connect the resumable writer to the backup lifecycle,
including bounded steps, destination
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

The initial 142-patch component run passes seven import/export unit tests, 45 SQL adapter
model tests, four C API unit tests, 15 C API model tests, 83 storage integration
tests and two storage unit tests. Strict owned-code lint passes. The source
guard stayed unchanged throughout the run. Patch 0142 contains the frontend
contract and reconstructs the installed source. Native checks are deferred until
the backup lifecycle consumes this contract; no native qualification is claimed
for this checkpoint. Mainline `5f36c3724663a60540a3df29ffc55f6249da082b` remains an
ancestor of the feature branch.

[Evidence hashes](catalog-transfer-logs.sha256) identify the component run, the
before/fix regression, retained setup failures and patch reconstruction.


## Incremental logical backup checkpoint

Patch 0143 adds the typed public backup handle and all five `sqlite3_backup_*`
functions. The production adapter exposes resumable imports and equivalent-image
stream resumption. Imports exclude ordinary reads, savepoints and publication
until complete; stale import handles cannot cancel a later transaction. Source
views acquired by a step are released before it returns. A caller's existing SQL
read remains active. Destination writer ownership applies only to the selected
catalog and is retained across steps. Cancellation restores all earlier batches.
Uncertain completion stays fenced under the original transaction identity.

Positive budgets copy record bytes in provider allocation units. Zero-budget
steps preserve progress, and negative budgets copy the remainder. External source
changes restart against a new certified image, including same-size changes.
Source allocation includes free units; the importer now preserves that capacity
subject to the destination limit. An empty source reports zero backup pages and
materializes the destination's single empty catalog unit, matching the pinned
SQLite probe. Schema version advances from the old destination and invalidates
its prepared statements after known commit. Stored records need no application
collation or SQL evaluation during transfer.

The three bounded-step regressions failed against the full-copy draft and pass
after the transfer change. Further regressions reproduced lost free allocation
and missing destination writer exclusion. Both pass after their fixes. Eighteen
backup C API model cases now pass in 0.58 seconds after compilation. The nine
storage import tests include failure injection at every destination write, with
and without preserved free allocation. The combined component run passes 188
tests and strict owned SQL, C API and storage lint in 80.85 seconds. All recorded
source guards stayed unchanged. The final installed frontend matches the
143-patch reconstruction, commit `e1e43e777cec52b6b6dfc5f0a38d280c05f370ca` and
tree `97448752f6cebe7ee3ab679b0f5c73bb8e1b2bd1`.

Two fresh RocksDB histories exercise the same core backup implementation through
Mako. One covers cancellation, writer exclusion, external source change,
preserved allocation, integrity and reopen. The other holds a rollback-journal
destination reader, checks Busy, releases it, retries and cancels. Both pass;
these tests do not qualify the native C ABI or the Masstree path. The C ABI is
covered by the model tests at this checkpoint.

Remaining work includes updates through the source connection, which currently
restart too; native/TEMP endpoints; bounded large-record storage I/O; async and
allocation-failure paths; physical SQLite page accounting; and deserialization.
The copied-byte budget currently permits a complete-record source read and
complete-record staging. No full backup or SQLite compatibility claim is made.

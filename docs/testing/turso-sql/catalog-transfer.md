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

## Local commits during incremental backup

Patch 0144 adds a bounded change observer for each backup. The production adapter
joins certified before/after identities for known local commits. It holds no
source lease between steps. An external write between local commits breaks the
chain. A valid local chain refreshes the copied prefix in the existing destination
transaction, preserving progress and its writer reservation. Cancellation still
restores the original destination, including after schema changes.

The KV receipt temporarily exports the original transaction reader and checks
every participant's acknowledged mutation count. The physical generation must
equal the captured generation plus that count. The receipt also verifies that
the original view and selected catalog had the same captured physical identity.
The first native runs exposed use of catalog-scoped counters against physical
snapshot identities. Those counters can start from zero when a scope is registered.
Using the original physical reader fixes the mismatch without changing snapshot
identity or adding a write that serializes SQL writers.

The initial mock regression restarted at one copied page instead of advancing
from two to three. All 21 backup API model cases now pass in 0.70 seconds after
compilation. The affected component run passed 99 SQL and C API tests plus strict
owned lint. Twelve KV model tests and five retained-reader protocol tests pass.
Two fresh native histories pass for publication identity and local continuation
followed by an external-write restart. The latter also completes a purely local
backup without the mock's conservative store-wide commit conflict. Earlier
native cancellation/reopen and rollback-reader cases pass in the first run.

Native failures `sql-backup-local-native-01` and `-02` remain frozen as verified
archives in their cold-artifact directories. Every regular file hash and symlink
target was verified before deleting the uncompressed directories. They were not
reopened or replayed. `sql-backup-local-native-03` passes the corrected cases.
The installed 144-patch frontend reconstructs commit
`528096ef916482b7ba2a01b9b0b58dabf44c41d6`, tree
`359c698d1e3cfaa2da7c078b5bd5c1a08c5e9e80`.

Pinned SQLite comparisons confirm local continuation and zero-budget refresh
after schema changes for persistent sources. They also expose a remaining
distinction: rolling back source writes in WAL mode restarts the backup, even
when committed contents are unchanged. The current adapter needs an explicit
restart notification for this case. Inherited source views, native/TEMP endpoints,
bounded large-record I/O and deserialization also remain open. Mainline was fetched
and remains an ancestor at `5f36c3724663a60540a3df29ffc55f6249da082b`.

## Source rollback and destination writer ownership

Patch 0145 gives change observers an explicit restart result. A WAL rollback
after storage writes invalidates progress even when the snapshot identity is
unchanged. The notification survives later local commits until the next backup
step consumes it. Each backup has its own observation state. Rewinding the
savepoint that started a transaction now uses a separate provider callback;
ordinary savepoint rollback keeps its previous behavior.

The pinned SQLite reference runs 28 cases on persistent sources without forced
cache spilling. Its results distinguish these events:

| Source event | WAL | Rollback journal |
| --- | --- | --- |
| Empty/read-only rollback | Continue | Continue |
| Full rollback after writes | Restart | Continue |
| Rewind the transaction-start savepoint | Restart | Continue |
| Nested savepoint or statement undo followed by commit | Continue | Continue |

The initial mock test retained two copied pages after a WAL rollback instead of
restarting. A second failing-before test found that restart released the original
destination writer and acquired a new one. Restart now cancels the import inside
the existing destination attempt, retaining its reservation. This applies to both
rollback notifications and external source changes. The model test checks the
actual writer identity across both events, then verifies release on cancellation.

All 26 backup model cases pass in 1.08 seconds after compilation. Source commits
still cause the model's documented store-wide validation conflict at destination
commit; the relevant cases explicitly check Busy, unchanged destination data and
successful retry. Four native histories complete without this artificial conflict,
covering both journal policies, local/external source changes, cancellation,
writer exclusion, integrity and reopen. The affected component run passes 104
SQL/C API tests and strict owned lint. Current compiled sources match both the
passing component and native manifests.

The installed 145-patch frontend reconstructs commit
`71a08d297356baf46ca5a69ff82f79bd673dcf2a`, tree
`4aae5d9b0cb3b2ee113f16eae4941ea5917afdb0`. Mainline was fetched and remains an
ancestor at `5f36c3724663a60540a3df29ffc55f6249da082b`. Retained-source provenance,
native/TEMP endpoints, bounded I/O, async/allocation failure and deserialization
remain open; this checkpoint does not establish full SQLite compatibility.

## Retained source identities

The adapter now carries each catalog's immutable image identity through retained
readers and certified successor transactions. Read-only commit or rollback keeps
the original identity. A known write commit uses its physical publication receipt
when available. Otherwise, the original view plus its committed overlay gets a
local identity that transfers only through an exact alias successor. The model's
successor case exercises this fallback because its receipt is unavailable for
inherited aliases. Every snapshot request still checks read authority; identity
does not grant access or keep a lease alive.

The SQLite comparison covers eight cursor lifecycles under each journal policy.
The original adapter failed the first case: completing a read transaction while
its cursor remained open restarted at one copied unit instead of advancing from
two to three. The corrected C API matrix preserves progress across commit,
rollback, local updates, backup starting on an already retained view and cursor
close. Separate cases cover adding another catalog and foreign writes. The latter
keeps the old image while its cursor is open, then restarts after cursor close.

All 29 backup model tests pass in 1.38 seconds after compilation. The affected
component gate passes 107 SQL/C API tests and strict owned lint. Four fresh native
RocksDB histories pass, covering both journal policies, committed overlays,
source refresh, final backup contents and integrity, local/foreign publication
tracking, and repeated schema successors. Native cases complete independent
catalog writes without the model's conservative store-wide conflict. The source
guards remained unchanged. No frontend or shared KV/runtime contract changed.

Mainline was fetched and remains an ancestor at
`5f36c3724663a60540a3df29ffc55f6249da082b`. The frontend remains at patch 0145.
Native/TEMP endpoints, bounded large-record I/O, async/allocation failures and
deserialization remain open.

## TEMP and native backup sources

Patch 0146 reads native B-tree roots and records directly into the logical
importer. Schema records supply root IDs; page types identify tables and indexes.
This avoids SQL execution and application collation callbacks during transfer.
Source counters describe physical source pages. The logical destination computes
allocation for its own layout instead of copying physical free-page geometry.

The first TEMP source regression failed because the endpoint was unsupported.
Further mock tests exposed fixed-width rowid accounting that exceeded a compact
source's allocation, acceptance of a TEMP-only private writer, and loss of the
destination reservation on a source Busy result. Compact varint accounting and
an early writer check fix those failures. Six pinned SQLite cases confirm the
TEMP source behavior, including Busy, local-update restart and empty completion.

The component gate passes 114 SQL/C API tests and strict owned lint. The 34 backup
C API cases include raw indexes, WITHOUT ROWID data, large values, 4,000 compact
rows, custom collations, cancellation and empty sources. Two core API model cases
use native file/memory sources and the production Mako adapter with MemoryBackend;
they verify foreign-write refresh and preservation of a held source reader.
The first file-source assertion incorrectly assumed UPDATE preserved the physical
page count. Its corrected expectation uses the new source allocation; the failed
fixture remains at `/tmp/mako-backup-native-source-2406624` in the build container.

Two fresh RocksDB histories pass. One covers TEMP-to-Mako writer ownership,
source restart, final contents, integrity and reopen. The other rechecks logical
incremental backup and preserved allocation with the compact record accounting.
The final component and native source guards match the current inputs.

The 146-patch frontend reconstructs commit
`500470e3537b07628d2a6255aef6992c66cf17d6`, tree
`7b37801f55bce13c47d3fec8e5600d704c0d89bd`. Mainline remains an ancestor at
`5f36c3724663a60540a3df29ffc55f6249da082b`. Native/TEMP destinations and native
MVCC sources remain unsupported. Native file-source local commits still restart;
native streams resume by ordinal and can reread earlier records. Bounded I/O,
async/allocation failures, private/URI opens and deserialization remain open.

## Native and TEMP backup destinations

Patch 0147 builds a private native image from the raw source records. It allocates
the destination roots before rewriting schema root references, and appends records
in their stored order without resolving functions or collations. The selected
destination pager holds its write transaction across incremental steps and source
restarts. Final installation journals each overwritten page before changing it
and replaces page 1 last. Cancellation rolls back the admitted destination.

The first TEMP destination test failed because the endpoint was unsupported.
The initial implementation then exposed a logical-only cursor invalidation path,
which is now conditional on the destination kind. A file-growth regression found
stale cached pages beyond the smaller replacement's end. The importer now removes
those pages from both the cache and dirty set before their numbers can be reused.
TEMP descriptions reload at the next schema access; the loaded description also
becomes the committed TEMP cache for later DDL rollback.

SQLite integrity checks after further file growth exposed missing native
auto-vacuum pointer-map updates. Native commit now reads schema roots through a
resumable raw cursor and rebuilds child, overflow and free-page entries before
preparing WAL frames. It does not invoke application callbacks during that work.
Incremental mode also uses the shared root and pointer-map allocation path.
Raw backup images mark their already-built maps current. This adds a full image
traversal to commits that modify native auto-vacuum databases; incremental map
maintenance and full native auto-vacuum behavior still need broader qualification.

Seven pinned SQLite reference cases cover replacement, cancellation, source
changes, empty sources, active destination readers/writers and page-size mismatch.
The focused mock run passes 38 C API backup tests and three core API tests. The
native-file destination test covers all three auto-vacuum modes, negative rowids,
indexes, WITHOUT ROWID data, cookies, cancellation, source updates, a second
connection, growth past a pointer-map boundary, savepoints, DDL rollback and reopen.
Pinned SQLite reports valid final files and the expected contents.

All 119 SQL/C API component tests pass. Strict lint initially rejected an
unnecessary borrow in the new fixture. Removing it changed no SQL or expectation;
the affected file test and strict SQL/C API/KV lint pass in 5.44 seconds. Two fresh
RocksDB histories pass in 129.17 seconds including compilation. They cover both
TEMP source ownership and Mako-to-TEMP-to-Mako transfer followed by Mako reopen.
Source guards stayed unchanged during every run. The final identity check records
the one test-only borrow change after the full component and native runs.

The retained failures include two compiler type errors, one installed-source copy
error, the cursor invalidation panic, cache-growth panic and pointer-map integrity
failure. Two fixture revisions incorrectly assumed schema-version assignment was
enabled, first in native Turso and then in the SQLite shell. The final fixture is
created by pinned SQLite with shell defensive mode explicitly disabled and checks
its starting cookie. Failed native-file fixtures remain in the build container;
no failed Mako runtime history was created by this batch.

The 147-patch series reconstructs commit
`0d18fe9640114b569f882d2240565e0927e4deab`, tree
`25d204f5b29458e0ec39f2d9d21f5474ab992612`. Mainline was fetched and remains an
ancestor at `5f36c3724663a60540a3df29ffc55f6249da082b`.
Native destinations reconstruct physical allocation rather than preserving the
source's exact pages and free-page geometry. Native MVCC, local file-source progress,
bounded I/O, allocation/I/O failures, private/URI opens and deserialization remain
open. Public C API opens still use registered Mako names; direct native file and
memory endpoints are exercised through the core API.

## Exact native page backups

Patch 0148 preserves the physical image for native-to-native copies without
encryption or external page codecs. Each step copies its page budget directly,
including free pages and auto-vacuum pointer maps. Page 1 is buffered until the
other pages have their original destination contents saved in the subjournal.
The common replacement helper also serves the existing logical-to-native
importer. Completion updates destination journal policy, schema cookie, format
caches and commit bookkeeping; other source bytes remain unchanged.

The regression failed before the change: its source had 296 pages and the rebuilt
destination had 139. It now checks identical page contents, page and free-page
counts, exact restoration on cancellation, foreign-source restart and retention
of an existing source read snapshot. Both ordinary and incremental auto-vacuum
fixtures pass, and pinned SQLite accepts the checkpointed destination files.
The first expanded fixture run opened auto-vacuum sources read-only because the
Turso option was omitted. The fixture now explicitly enables that option; its
failed native-file directory remains in the build container. No failed Mako
runtime history was created by this batch.

All 120 SQL/C API component tests and strict owned SQL/C API/KV lint pass in
47.41 seconds. Two fresh RocksDB histories pass in 130.88 seconds including
compilation, covering TEMP source ownership and Mako/TEMP round trips with
reopen through the shared replacement code. Both final source guards match the
current inputs. The focused regression took 2.55 seconds to compile and 0.58
seconds to execute without Mako.

The 148-patch series reconstructs commit
`98e4a624071cf13af8a6f8ac754a3382928a114a`, tree
`e6cf8b6f3b2e0e42cb9d48b43565a08dc070c8d9`. Mainline was fetched and remains an
ancestor at `5f36c3724663a60540a3df29ffc55f6249da082b`. Codec conversion still uses
record reconstruction. Reserved-space changes, the locking-byte page, I/O and
allocation failures need targeted coverage. Local native file-source writes
still restart; private/URI opens, deserialization and final compatibility remain
open.

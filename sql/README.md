# Experimental Mako SQL adapter

This leaf workspace connects pinned Turso SQL processing to Mako's shared
transactional KV API and `mako-sql-storage` logical trees. Tables, indexes,
schema records and cookies belong to Mako transactions. Turso's memory database
provides execution buffers and temporary processing; its database/WAL files do
not store authoritative user data.

Run `SQL_BUILD_DIR=/build bash ci/sql.sh formal` in the build container to
check the [SQLite application contracts and storage proofs](verification/README.md).
This mode runs independently of the frontend build. It checks 135 SQLite
contracts, 14 native Mako contracts and 48 shared production functions.
Run `bash ci/sql.sh formal-native` with the installed frontend and native
linker for the matching integration tests on the selected engine. See the
[verification record and C probe](../docs/testing/turso-sql/formal.md)
for the boundaries of the proofs and known differences.

Prepare the pinned frontend with `python3 scripts/sql/prepare_turso.py`. Build
and test inside the Mako build container. Start SQL development with the
production adapter over the reusable in-memory KV provider:

```sh
export CARGO_TARGET_DIR=/build/target CARGO_BUILD_JOBS=4 SQL_BUILD_DIR=/build
bash ci/sql.sh adapter-model
bash ci/sql.sh adapter-model-capi
bash ci/sql.sh adapter-model-corpus
```

These commands use the real SQL adapter and logical trees through
`mako_kv::Backend`, with no Mako node, RocksDB, Masstree or RPC dependency.
After setup, use the development command for an edit/test loop:

```sh
bash ci/sql.sh dev failed_statement_and_nested_savepoint
bash ci/sql.sh dev
```

The optional filter selects tests in both SQL and C API packages. An unmatched
filter fails. This mode reuses the installed frontend, SQLite oracle and Cargo
cache. It does not reconstruct the patch series, build the oracle, run lint or
start Mako. It reports build and test timings separately in its log. Source
verification and broader qualification remain part of the checkpoint commands.
Both packages use one combined frontend feature configuration to avoid rebuilds
caused by alternating package selections. The equivalent direct command is:

```sh
export MAKO_SQLITE_ORACLE=/build/sqlite-oracle/sqlite3
cargo test --locked --manifest-path sql/Cargo.toml \
    -p mako-sql -p mako-sql-capi --no-default-features \
    --lib --test model -- --test-threads=1
```

For external C comparisons with pinned SQLite, select one or more suites by
name during development. Omit the names for bindings, owners and raw callbacks.

```sh
bash ci/sql.sh dev-c-fixtures client-data string-utilities
bash ci/sql.sh dev-c-fixtures journal-transitions journal-attached journal-mixed
```

The [journal tests](../docs/testing/turso-sql/journal-busy.md) cover
busy callbacks, pending writers and cancellation. Use
`bash ci/sql.sh dev journal_wait` for the two focused Rust tests.

The C fixture command builds the model consumer and uses the installed frontend.
It checks SQLite identity, native dependencies and model controls. Use
`adapter-model-c-fixtures` for patch verification or custom fixture specs.
The [model development guide](../docs/testing/turso-sql/model-development.md)
describes test selection and the provider's limits. It does not model networking,
durability or recovery. Run `bash ci/sql.sh adapter` at integration checkpoints
with the native build environment configured.

For [SQLite's public Tcl regressions](../docs/testing/turso-sql/sqlite-tcl.md),
use the Ubuntu build container with `tcl-dev`. The default smoke selection
runs `insert.test` and `unique.test`. Named files run in isolated processes
against SQLite testfixture, a stock binding control and the KV mock.
The first run downloads the pinned sources and builds testfixture.

```sh
bash ci/sql.sh dev-tcl
bash ci/sql.sh dev-tcl insert.test altertrig.test select3.test
bash ci/sql.sh adapter-model-tcl insert.test unique.test
```

For SQL corpus tests against the installed frontend and shared KV mock,
run the following in the build container.

```sh
bash ci/sql.sh dev-corpus
bash ci/sql.sh dev-corpus turso-sqltests/explain-query-plan-json.sqltest \
    --filter the-json-tree-matches-the-text-rows
```

The default runs eight cases. Supply paths relative to Turso's
`sqlite/conformance` and repeat `--filter` to select multiple names.
The log includes JSON results. An empty or all-skipped selection fails.
Use `adapter-model-corpus` to verify the patch series as well.

Both commands import existing SQLite fixtures through the shared
loader. Set `MAKO_SQL_CORPUS_DEFAULTS` to the generated defaults directory when
using `:default:` cases. Each model case gets an isolated KV store. The runner
retains source database/WAL copies and SQL traces under `MAKO_SQL_CORPUS_ROOT`,
or the system temporary directory when unset. DELETE-mode fixtures retain
their journal policy. The [reader exclusion tests](../docs/testing/turso-sql/model-readers.md)
cover pending writers, retained cursors and idle WAL connections in the model.
Unsupported import formats and checkpoints still fail explicitly.

`adapter` rebuilds and checks the pinned SQLite oracle, runs native SQL histories, sequential
result/error/transaction-state comparisons, and the existing KV histories under this workspace's lockfile, then runs strict
Clippy. It uses the established fresh-process runner. The root Mako workspace
can still build without a Turso checkout. Full Turso model/core/conformance
checks remain separate `ci/sql.sh` commands. The `mako-sql-cli` application
provides the [embedded `mako_sql` command](mako-sql-cli/README.md). Use
`bash ci/sql.sh cli` for its process recovery and production-build checks.

The test-only `mako-sql-corpus` package runs the upstream SQL test DSL through
`mako_sql::Database` and native Mako storage. `bash ci/sql.sh mako-corpus` selects
the full upstream corpus and Mako-owned SQL regressions; optional paths after
`mako-corpus` select a recorded
slice relative to Turso's `sqlite/conformance` directory. Set
`MAKO_SQL_CORPUS_ROOT` to retain the durable node and per-database SQL traces.
The runner supports fresh writable and read-only memory/temp configurations as
isolated Mako namespaces. It also imports ordinary SQLite fixtures through bound
SQL values, preserving hidden rowids, indexes, views, triggers, sequences,
user_version, application_id and schema_version. It verifies metadata after
assignment, including negative and zero schema versions.
A fixture becomes an immutable Mako template. Writable cases receive separate
namespaces copied through scoped KV transactions. Read-only cases share the
template through immutable SQL handles with fresh connection and TEMP state.
SQL cannot enable writes to that template with `PRAGMA query_only=OFF`.
The [reuse checkpoint](../docs/testing/turso-sql/readonly-fixture-reuse.md)
records isolation checks and the eliminated per-case copies.
Setup batches do not divide transactions issued by a test. Failed or uncertain
setup attempts retain their artifacts and never expose a partially loaded handle.

The `mako-corpus` gate generates both upstream default fixtures with seed 42 and
10,000 users in its run directory. Set `MAKO_SQL_CORPUS_DEFAULTS` to use an
existing directory containing `database.db` and `database-no-rowidalias.db`.
The native Turso generator only prepares input data. Queries under test always
execute through Mako. `SQL_CORPUS_GENERATOR_TARGET_DIR` selects the generator's
Cargo build cache, defaulting to `$SQL_BUILD_DIR/target`.

Fixture input files must stay unchanged during the run. The loader hashes and
archives both the SQLite database and its WAL, verifies their identity around
import, and logs import/copy timings. Each input file is limited to 128 MiB and
the logical template cache to 64 MiB. Unsupported virtual/WITHOUT ROWID tables
and inaccessible hidden rowids fail explicitly. TEXT import preserves raw bytes,
including values that cannot be projected as a Rust string. Metadata
that does not match after assignment also fails explicitly. These are import limitations, not compatibility waivers. Physical
corruption fixtures and SQLite file verification also need separate treatment.
Full-corpus qualification remains open. `ci/sql.sh conformance` remains the native Turso
storage regression, separate from Mako compatibility evidence.
For logical rowid tables, Turso can build a statement-local index for
equality probes on the preserved right side of a RIGHT or FULL JOIN. It
checks unmatched rows separately against the original table. Both
`NOT INDEXED` and `PRAGMA automatic_index=OFF` disable this choice.
See the [outer join checks](../docs/testing/turso-sql/outer-join-cost.md).

The [runner checkpoint](../docs/testing/turso-sql/corpus-runner.md) records the
initial 140-case slice and native runner test on both engines. Production SQL
dependency checks exclude the corpus libraries and test helpers.

For the Masstree path, provide the native storage link environment
and use `SQL_STORAGE_ENGINE=masstree bash ci/sql.sh adapter` or `cli`. This
enables the `masstree-engine` feature and runs the same histories against that
physical engine. The [point-validation](../docs/testing/turso-sql/masstree-point-validation.md)
and [writer-counter](../docs/testing/turso-sql/masstree-writer-lanes.md) checkpoints
fix the earlier distinct-key conflict and reduce snapshot writer contention.
Complete SQL/KV/CLI histories pass; broader recovery and sanitizer work remains.

An embedded caller supplies an `Arc<dyn mako_kv::Backend>`, a physical table ID,
and a stable 16-byte database namespace to `mako_sql::Database::new`. The table
must have `"access": "sql"` in its `TableSpec` configuration. Existing configs
without `access` keep ordinary raw ownership. SQL sessions use `Backend::begin_sql_scoped`
and can access only their namespace within that physical table. Ordinary KV sessions, exported readers
and the gateway reject SQL-owned tables; Rocks omits them from its column families.
The ownership setting is part of the durable schema identity and cannot change
on reopen. SQL namespaces separate logical catalogs within the owned table.
`initialize` creates metadata transactionally and preserves an existing policy.
New databases default to WAL-compatible concurrency. To create a rollback-policy
database, call `initialize_with_policy(JournalPolicy::Rollback)`. This explicit
initializer verifies an existing policy and refuses a mismatch. A connection's
first schema probe loads the durable policy from Mako metadata.
`connect` opens a SQL connection without starting another Mako runtime. The
connection exposes Turso's preparation, binding, execution and row APIs.
`connect_readonly` opens the same initialized namespace with immutable SQL read
permission. `PRAGMA query_only=OFF` cannot enable writes on that handle. Read-only
IMMEDIATE and EXCLUSIVE capture a read view immediately without reserving writer
ownership. Actual persistent writes, including DDL and metadata, return READONLY.
Same-policy journal requests and rollback variants are allowed; a durable policy
change returns READONLY. SQLite can instead return BUSY or IOERR_LOCK when a
read-only WAL file changes mode. That physical error mapping remains a known
compatibility difference. TEMP schema support and SQLite C handle/reset
compatibility remain separate work.
`PRAGMA schema_version=N` follows SQLite with defensive mode disabled. It writes
transactional catalog metadata and refreshes the connection's schema cache.
DDL increments the signed 32-bit cookie with wraparound. Rollback restores it;
read-only and `query_only` connections reject assignments with READONLY. A new
connection loads the catalog even when its stored cookie is zero.

[Defensive mode](../docs/testing/turso-sql/defensive.md) is off by default.
Enable it per connection with `SQLITE_DBCONFIG_DEFENSIVE`. Schema version
assignments still need write permission and leave the version unchanged.
DDL continues to advance it. Requests for journal mode OFF return the
current mode. Changing the setting expires prepared statements.

[Writable schema](../docs/testing/turso-sql/writable-schema.md) is off
by default. Enable it with `SQLITE_DBCONFIG_WRITABLE_SCHEMA` or
`PRAGMA writable_schema=ON` for direct catalog repairs. Defensive mode
still blocks writes. Use `PRAGMA writable_schema=RESET` to disable writes
and reload the edited definitions. Direct edits can make existing data
unreadable. Use ordinary DDL for routine changes.

`PRAGMA query_only` changes a connection flag. Writes can be prepared while the
flag is enabled and fail with READONLY when executed. The failure preserves
existing private writes and savepoints; a running writer can finish. IMMEDIATE
and EXCLUSIVE also fail under `query_only`, including on a fixed read-only
handle. Preparing the flag setter applies its value, and stepping it expires
prepared statements, following SQLite's PRAGMA timing. Literal conversion uses
SQLite's boolean rules, so `YES` enables it while `0.5`, `256` and `-1` disable it.
Journal-mode transitions remain allowed, as in SQLite.

SQL transactions allow up to 65,536 staged logical objects. A row or index entry
can own several objects. Private state remains bounded to 32 MiB, 65,536 undo
entries and 1,024 savepoints; native encoded prepare limits also apply. These
bounds never split a SQL transaction into separate commits. See the
[larger-statement checkpoint](../docs/testing/turso-sql/large-statements.md)
for savepoint, scan and integrity-check histories.

`PRAGMA integrity_check` and `quick_check` validate Mako's logical objects in
one certified transaction view, including the connection's private changes.
The structural pass checks catalog roots, allocation metadata, node and record
ownership, key order and leaf depth. Retired generations remain valid during
bounded garbage collection. Turso then checks SQL constraints and index contents.
A structural defect returns one diagnostic row and stops traversal. Backend
failures and the current 262,144-reference bookkeeping limit remain execution
errors, never `ok`. This checks logical SQL storage; Mako's engine and journal
recovery checks remain separate.

`Value::Text` preserves its original bytes, including invalid UTF-8 and embedded
NUL characters. Use `as_bytes()` for byte access and `as_str()` for a checked
Rust string conversion. C text APIs and SQL operations retain the TEXT storage
class. The CLI documents its distinct JSON representation for invalid TEXT.
Incremental BLOB reads, writes and reopen use the same logical records and
transaction ownership as SQL statements. See the
[BLOB checkpoint](../docs/testing/turso-sql/blob-raw-text.md) for expiry,
rollback and retained-reader behavior.

`Row::get` returns an argument error when a column index is outside the row.
`Row::get_value` panics on an invalid index. Both check before accessing row
memory, and a rejected index does not advance the statement. See the
[row-access qualification](../docs/testing/turso-sql/row-bounds.md).

Opening or initializing can fail before a connection exists. `OpenError.storage`
keeps the original Mako error and transaction identity. A connected caller uses
`last_storage_error` for that information. For `UnknownCommit`, resolve the saved
identity with `Database::resolve`. Resolution never replays SQL, refreshes a lost
view or reactivates an uncertain connection. Ordinary SQL operations currently
wait synchronously for the shared KV command lane.
After a process restart, even a schema-read completion can return
`UnknownCommit` while participants reconnect. Resolve its saved identity and
use a fresh SQL connection after resolution. The
[recovery qualification](../docs/testing/turso-sql/prepared-recovery.md) covers
this fencing behavior and a coordinator crash during partial commit installation.


An open read cursor can survive COMMIT or ROLLBACK and later writes on the same
connection. Before opening the later writer, Mako checks that a new transaction
would see the old base plus that connection's confirmed committed effects.
Foreign publications return BUSY_SNAPSHOT and leave the old reader usable.
Pending writers return ordinary BUSY. A lost successor commit reply fences the
connection and preserves the successor transaction's identity for resolution.

Under the WAL policy, `BEGIN IMMEDIATE` and `BEGIN EXCLUSIVE` reserve writer ownership for the database namespace. Readers
continue, while another connection's write admission returns BUSY. An existing
writer promotes in its original transaction without replaying private effects.
Savepoint rollback keeps the reservation; transaction completion releases it.
A fresh failed BEGIN can retry after the competing writer finishes. An existing
stale reader reports BUSY_SNAPSHOT, extended code 517, and keeps its old view.
The reservation callback completes synchronously, like the current KV client.

Under the rollback policy, ordinary writes reserve the namespace and EXCLUSIVE
also excludes foreign readers. Explicit COMMIT or outermost RELEASE can return
BUSY while retaining private rows and savepoints. Pending exclusion blocks new
readers while existing readers finish. An automatic write rolls back when its
busy handler declines a retry; a later caller step can restart the statement.
An existing reader's failed EXCLUSIVE keeps pending exclusion until that reader
finishes, including across read-only COMMIT or ROLLBACK.

`PRAGMA journal_mode` reports `wal` for WAL databases. Rollback databases start
with `delete` and allow connection-local `persist`, `truncate`, `memory` and `off` variants. A
new connection starts with `delete`; variant changes survive transaction rollback.
Once a transaction has modified storage, SQLite-compatible mode requests return
the current mode without changing it, even after savepoint undo. An empty writer
or unchanged row update can still change a rollback variant. Case-insensitive prefixes select a mode, and an empty string selects `delete`.
Unknown strings and numeric arguments return the current mode. Same-policy requests preserve transaction state and readers.
An unfinished journal-mode result cursor holds later implicit reads and writes
open on the connection. The last such cursor commits deferred writes on Done,
reset or close. COMMIT, SAVEPOINT and RELEASE return BUSY while it remains open;
DROP TABLE and DROP INDEX return LOCKED. ROLLBACK and ROLLBACK TO remain allowed.
Statement ABORT preserves earlier private writes. Deferred foreign-key failure,
interruption and declined BUSY at implicit completion roll back the transaction.
The [journal-query qualification](../docs/testing/turso-sql/journal-query.md)
records these histories and their SQLite comparisons.
Connections can switch between WAL and rollback outside an active transaction
or storage statement. Leaving WAL also requires idle WAL peers to close. The
first result row owns a private header transaction until statement completion.
An unqualified change stages all persistent catalog headers and joined writes
in that same Mako transaction. Rollback can leave a cached mode that
differs from the durable header until actual storage access refreshes it.
The [transition qualification](../docs/testing/turso-sql/journal-transitions.md)
records these lifetimes and original connection-lease ownership. The
[journal-options qualification](../docs/testing/turso-sql/journal-options.md)
adds OFF, abbreviated names and numeric arguments. OFF retains Mako's durable
atomic commit, rollback and recovery guarantees. Mako's configured transaction
log owns durability; no SQLite WAL or Turso pager stores authoritative user data.
[`PRAGMA journal_size_limit`](../docs/testing/turso-sql/journal-size-limit.md)
keeps a separate signed 64-bit setting for main, TEMP and each attachment.
Assignments take effect during preparation. Closing the database discards
its value. The setting does not change Mako recovery log retention.
`PRAGMA synchronous` keeps a connection-local setting for each catalog and
matches SQLite's level reads, aliases and transaction restrictions. Mako's
configured commit durability remains in force at every setting. TEMP stays OFF.
See the [synchronous-control qualification](../docs/testing/turso-sql/synchronous.md).
[`PRAGMA legacy_alter_table`](../docs/testing/turso-sql/legacy-alter.md)
and `SQLITE_DBCONFIG_LEGACY_ALTER_TABLE` control table renames on the current
connection. Legacy mode leaves views and trigger bodies referring to the
original name. Foreign key references follow the rename in legacy mode
only when foreign key enforcement is enabled.
[Foreign key enforcement](../docs/testing/turso-sql/foreign-config.md)
is local to each connection. Set `PRAGMA foreign_keys=ON` before beginning
a transaction. The C option `SQLITE_DBCONFIG_ENABLE_FKEY` can also change
enforcement in a transaction. Disabling it preserves deferred violations
already recorded by the transaction.

[Trigger and view controls](../docs/testing/turso-sql/object-config.md)
default to enabled. `SQLITE_DBCONFIG_ENABLE_TRIGGER` controls the target
table's own triggers. A TEMP trigger on a persistent table can still fire.
`SQLITE_DBCONFIG_ENABLE_VIEW` controls reads of persistent views. Disabling
reads still permits an INSTEAD OF INSERT that only uses the supplied row.

[Schema trust](../docs/testing/turso-sql/trusted-schema.md) defaults to
enabled on each connection. Set `PRAGMA trusted_schema=OFF` or pass zero
to `SQLITE_DBCONFIG_TRUSTED_SCHEMA` to limit which application functions
can run from persistent schema objects. A change through the C API expires
prepared statements on that connection immediately.

[Double-quoted strings](../docs/testing/turso-sql/dqs.md) are enabled by
default for compatibility with the pinned SQLite build. An existing column
takes precedence. To catch misspelled identifiers, set both
`SQLITE_DBCONFIG_DQS_DML` and `SQLITE_DBCONFIG_DQS_DDL` to zero on each
connection. Use single quotes for string literals.
[Renaming or dropping a column](../docs/testing/turso-sql/alter-dqs.md)
resolves quoted names against the original table. When DQS_DDL is on, a legacy string
in a CHECK, generated column or index expression becomes single-quoted.
When DQS_DDL is off, the same expression can block either operation.
[Views and triggers](../docs/testing/turso-sql/alter-dqs.md#views-and-triggers)
use DQS_DML for these strings. A TEMP view with an explicit database
qualifier continues to read that database even if a local table shadows it.

Native `locking_mode` remains unsupported. `PRAGMA wal_autocheckpoint` keeps
SQLite's connection-wide threshold, initially 1000. Mako produces no SQLite
WAL frames, so this value never triggers a provider checkpoint. Mako retains
control of its recovery schedule.
SQL `wal_checkpoint` and the C checkpoint API now request Mako recovery
maintenance. They do not create a SQLite WAL. SQL success reports `0|-1|-1`,
and the C frame counters remain unavailable. An owned transaction on the
selected catalog returns LOCKED; peer readers and private writes survive
maintenance. Modes request the existing Mako shard checkpoint operation and
retain its configured durability. A failed request can follow completed
maintenance on some shards, so it is not an atomic backup. Historical RPC
failures remain open. See the
[checkpoint evidence](../docs/testing/turso-sql/recovery-checkpoints.md).

`PRAGMA page_size` uses SQLite format metadata, separate from logical tree-node
sizes and the execution pager. Valid initial sizes are powers of two from 512
through 65536. Opening a connection certifies one scoped format-header read
through ordinary OCC/2PC. This operation returns no SQL view or connection membership and remains
available during SQL reader exclusion. It retains routing, authority and uncertain
outcome checks. Cached getters use that cache without starting a SQL data transaction. Actual database
access refreshes the cache. New TEMP stores inherit the connection's current
size. The first admitted write materializes the format in its Mako transaction.
Savepoint undo retains that materialization, while full rollback discards it
and keeps the local choice until the connection closes. Failed completion fences
cached getters with the original outcome identity.

The logical format header is version 4 and stores policy plus page size, with
zero marking an unmaterialized SQL database. Earlier development headers and
invalid geometry are rejected without recreating data. Fixture import preserves
both the stored size and an empty source's unmaterialized state. These changes
have focused native, recovery and fixture checks; combined qualification with
schema renames is still pending. Cached metadata preparation under exclusion now
avoids catalog reads and retains the provider failure fence. Its focused Mako
histories pass on both engines. Physical export APIs remain part of application
compatibility work.

Logical page controls use a transactional allocation
ledger and version-2 or version-3 tree metadata with live encoded-byte counts. Each live tree
uses `max(1, ceil(encoded_bytes / page_size))` units. Encoded bytes include tree
nodes, external keys and record values. KV key prefixes, control metadata, old
versions and retired generations pending collection are excluded. These units
measure the logical SQL image, not SQLite file pages or Mako's physical disk use.

External keys and record values larger than 64 KiB use bounded KV chunks.
The first chunked write promotes that tree to version 3 in the same transaction;
savepoint rollback restores its previous format and objects. Version-2 raw
records remain readable. Older readers reject version-3 trees. The storage
decoder permits the pinned frontend's one-billion-byte record limit, but SQL
writes still obey Mako's 32 MiB transaction budget, including other effects and
undo. Full SQLite size compatibility is therefore still open. See the
[record format and qualification](../docs/testing/turso-sql/record-chunks.md).
Dense packing, overflow and node layouts can therefore produce different counts
from an equivalent SQLite file.

`page_count` reports the allocation high-water count in the current certified
view. `freelist_count` reports allocated units available for reuse. With
auto-vacuum disabled, deleting or clearing data releases units without shrinking
that high-water count; a new tree
can reuse them. Initialization exposes zero until the SQL header materializes.
Savepoints and full rollback restore the ledger with the corresponding data.
Integrity checks recompute live payload bytes and compare the tree and database
counters. Unsupported old headers and tree metadata are rejected.

`auto_vacuum` supports NONE, FULL and INCREMENTAL over Mako. FULL reclaims free
logical units at commit. `incremental_vacuum(N)` reclaims at most N units and
yields one zero-column row per step. Reset keeps completed steps; transaction
and savepoint rollback undo them. Retained readers keep their original data.
Header version 5 stores the mode with page size and journal policy. Switching
between disabled and enabled formats requires logical `VACUUM`. Its rebuild
preserves rows and indexes in one Mako transaction. See the
[auto-vacuum tests and limits](../docs/testing/turso-sql/auto-vacuum.md).

`VACUUM INTO 'backup.db'` exports a consistent Mako snapshot into a standalone
SQLite file. It copies tables, indexes, views, triggers and sequences, including
registered index collations. The source can be readonly. Pending page-size and
auto-vacuum requests apply to the output without changing the source. The file
must be absent or empty. Cancellation cleans up the source transaction; a failed
export can leave an incomplete destination file. See the
[export checks and remaining limits](../docs/testing/turso-sql/vacuum.md#sqlite-file-export).


`max_page_count` is a per-connection, per-catalog setting. It survives rollback
and resets to 4294967294 after reconnect. Zero and invalid arguments query it;
positive requests clamp to that upper bound and the current allocation count.
Existing growth by another connection raises the observed floor. New allocation
beyond the effective limit returns SQLITE_FULL. Tree mutations enforce the limit
before releasing their undo mark, charging the final tree image after rebalance.
The SQL frontend rolls back the failing statement when it has a statement
journal. Otherwise it rolls back the whole transaction, including private catalog
writes. The storage candidate passes 50 tests and strict Clippy. All 175 logical
models pass, including comparison of both FULL rollback scopes with SQLite.
The 202 pinned reference steps are unchanged. Both Mako engines pass 24 affected
native histories and strict SQL Clippy. The frontend passes 1,874 core tests and
24,150 native SQLite SQL cases, with nine existing core ignores and 873 SQL skips.
The first Mako run exposed the statement-journal rollback mismatch; its failure
and executable are retained. See the [capacity qualification](../docs/testing/turso-sql/capacity.md).
The complete integrated SQL gate remains required.

The [replication qualification](../docs/testing/turso-sql/replication.md) covers
three application/replica processes for one logical owner on both engines.
Committed rows, indexes and catalog survive leader replacement. Lost commit
replies resolve the original ID without replay, and an isolated idle WAL
connection retains its original fence after observing the new term.
The [multi-owner qualification](../docs/testing/turso-sql/distributed.md) adds
SQL row/index/catalog transactions across two owners, scans through split index
nodes, and reader/writer drainage during range migration on both engines.

Constraint errors retain `LimboError::ConstraintViolation` and its kind.
Use `sqlite_extended_result_code()` for the subtype, such as 2067 for UNIQUE.
Messages remain unchanged. The CLI reports the same codes in `sqlite_code`.
The [constraint qualification](../docs/testing/turso-sql/constraint-codes.md)
covers seven classes and transaction outcomes. The [C binding](mako-sql-capi/README.md)
has separate reset/finalize, callback and error-lifetime qualification.
Both engines omit [nine application functions](../docs/testing/turso-sql/c-api-symbols.md#unsupported-application-functions)
that upstream Turso does not implement.

This is an implementation checkpoint, not full SQLite compatibility. Current
gaps include:

- Malformed catalog handling and remaining cancellation cases.
- Broader two-engine recovery, sanitizer coverage and writer scaling.
- Larger records, storage-facing pragmas, the remaining SQL corpus failures,
  missing C APIs and external SQL session transport.

The logical frontend supports connection-private TEMP tables, indexes,
transaction undo and registered persistent attachments. VACUUM and remaining
native page operations still require work. The
full target and remaining exit checks are in
[the implementation plan](../docs/plans/turso-sql.md).

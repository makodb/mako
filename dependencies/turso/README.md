# Turso SQL processor dependency

`pin.toml` identifies the upstream source, original lockfile and license.
`series` lists our patches in application order. The checked-out source stays
under the ignored `build_sql/turso` directory. Mako owns the distributed
storage integration; this dependency supplies SQL processing.

Prepare the source from the repository root:

```sh
python3 scripts/sql/prepare_turso.py
python3 scripts/sql/prepare_turso.py --verify-only
```

The script refuses to discard edits, switch an existing checkout to a different
revision, or accept a partially applied patch series. After editing Turso,
save the reviewed diff as a patch here and update `series`. Verification must
then report the expected patched tree. To try a different pin, use a new
`--source` directory and qualify it before changing this manifest.

Build with Mako's pinned Rust 1.97.1 in the build container. Turso declares
Rust 1.88 upstream; the shared build uses the newer Mako compiler. Use its
checked-in `Cargo.lock` with `--locked`. Upstream source and dependency license
notices remain in the checkout as `LICENSE.md`, `NOTICE.md`, and `licenses/`.

The unmodified pin passed its core and SQL regression baselines with Mako's
toolchain. The first patch permits logical cursors without a pager. The second routes
ordinary SQL, catalog metadata and transaction effects through backend sessions
with an instrumented model for integration tests. The third adds named
savepoints, shared reader lifetime and cancellation checks. The fourth rejects
unmapped native storage operations on logical connections. The fifth lets a
writer commit while readers retain their view and defers pre-read savepoint
capture in the model. The sixth preserves those readers on writer failure and
keeps savepoints deferred through schema preparation. The seventh keeps an
active logical snapshot when an older prepared statement recompiles. The eighth
returns logical cleanup failures together with the original operation error.
The ninth preserves active readers across explicit read-only rollback. The
tenth invalidates persistent cursors after schema rollback while preserving
local sort buffers. The eleventh permits rollback with unfinished logical
writers, preserves buffered RETURNING results and rejects resumed stale writes.
The twelfth matches SQLite interrupt behavior for logical statements, including
pending writes and uncertain completion. The thirteenth passes explicit
IMMEDIATE and EXCLUSIVE intent to a synchronous provider reservation callback,
including promotion of an existing writer, and preserves BUSY_SNAPSHOT's
extended error code. Providers opt in to each mode; Mako supports IMMEDIATE.
The fourteenth adds a provider journal-policy callback and rejects native
journal controls on logical connections. Mako reports a fixed WAL-compatible
policy and supports both IMMEDIATE and EXCLUSIVE through its own reservations.
The fifteenth admits logical commit before releasing transaction state. BUSY
preserves explicit transactions and savepoints; an autocommit write rolls back
when its busy handler declines a retry. Pending commit I/O resumes the original
outcome without requesting admission again.
The sixteenth keeps logical journal queries active through their result cursor.
Later writes use statement savepoints and commit when the last journal cursor
finishes. COMMIT, savepoint and DROP guards include journal activity; schema
reprepare retains its private transaction. Reset handles precommit BUSY through
rollback, and deferred foreign-key failures use logical cleanup with the
original error preserved.
The seventeenth checks public row-column indices before pointer arithmetic.
The typed getter returns an argument error for an invalid index; the raw getter
panics without reading outside the result row.
The eighteenth routes journal transitions through provider-owned transactions.
The nineteenth accepts numeric journal arguments as policy queries.
The twentieth exposes immutable logical read-only access, opens reserved BEGIN
modes as reads on those handles, and accepts ON/OFF keywords for query_only.
The logical model checks write rejection and reserved read-view capture.
The twenty-first implements logical schema-version assignments with SQLite's
nondefensive semantics, signed wraparound and transactional cache refresh. A
connection loads the logical catalog before trusting any cached cookie, including
zero. Logical connections use their own certified schema view instead of the
shared cache's numeric version ordering. Native schema-version assignments remain
ignored. The model covers private DDL, rollback, active cursors, read-only access,
shared caches and reopening at zero.
The twenty-second checks logical query_only write refusal during execution,
before transaction access. Accepted operations keep their admission across I/O
suspension. Preparing the flag setter changes its value; executing it expires
prepared statements, as in SQLite. Boolean token conversion now matches SQLite,
including fractional prefixes, signed arguments, hexadecimal values and byte
truncation. Native storage retains its existing preparation checks.
The twenty-third validates logical objects before SQL integrity checks.
The twenty-fourth routes WITHOUT ROWID primary trees through logical cursors,
reuses primary-key collation/order metadata, and distinguishes full row records
from secondary-index records in integrity checks. Record affinities now follow
stored column order. This enables basic inserts, reads and schema changes.
The twenty-fifth retains WITHOUT ROWID primary-key tuples for DELETE, re-seeks
them around BEFORE triggers, and reuses statement rollback, OLD images and
RETURNING. Trigger bodies and WHEN clauses reject hidden rowid aliases on
WITHOUT ROWID tables while accepting declared columns with those names.
Rowid tables retain their existing integer RowSet path. The twenty-sixth adds
UPDATE with retained primary keys and UPDATE FROM values. It preserves primary
key affinity/collation, constraint policies, trigger row images and RETURNING.
The twenty-seventh adds secondary indexes with complete primary-key locators,
constraint ordering, REINDEX, schema changes and stored-order input conversion.
The twenty-eighth adds UPSERT targets and complete-key updates with corruption
checks and trigger re-seeks. The twenty-ninth adds REPLACE with SQLite's
constraint and deletion order, and primary-row overwrite for payload-only
updates. The thirtieth adds foreign keys on these tables, complete-key parent
and child probes, deferred checks, all actions and DROP's implicit deletion.
It also fixes primary insertion order and UNIQUE-index sorter comparisons.
The thirty-first corrects DROP's implicit-deletion counts, transferring them to
the enclosing statement so constraint failures do not publish deleted rows.
The combined checkpoint passes both Mako engines' complete adapter suites and
1,955 selected SQL cases per engine. The thirty-second adds recursive trigger
execution and REPLACE delete-trigger behavior. The thirty-third fixes rowid
UPDATE mutation order. The thirty-fourth adds INSTEAD OF view writes and a
dialect hook for qualified-column diagnostics. Their native frontend suites
pass. Mako's RocksDB qualification passes native/replica/distributed histories,
then finds a required stored-schema-text mismatch in its SQLite differential
gate. Remaining Mako checks are incomplete; see the
[trigger/view evidence](../../docs/testing/turso-sql/triggers-and-views.md).
The thirty-fifth adds connection-private TEMP transactions and completion after
an admitted main commit. The thirty-sixth adds TEMP metadata and checkpoint
cursor ownership. The thirty-seventh matches SQLite's `temp_store` parsing and
replacement rules. Their frontend suites pass; combined Mako qualification
is in progress. The thirty-eighth preserves SQLite CREATE source text and
reloads TEMP trigger ownership from the catalog database. It passes the full
native SQL corpus, logical models, core tests and shared PostgreSQL SQL tests.
See the
[TEMP and schema-text checkpoint](../../docs/testing/turso-sql/temp-and-schema-text.md).
The thirty-ninth adds private TEMP journal policy, keeps transaction modification
state through savepoint undo, and refreshes prepared global setters after TEMP
header writes. The fortieth orders cross-schema TEMP triggers before RETURNING
and table-own AFTER triggers afterward, with DELETE cascades before result
expressions. Both pass their frontend suites and are integrated for Mako checks.
The earlier selected Mako corpus found one remaining main-page-size read failure;
the combined checkpoint is still incomplete.
The forty-first preserves original ADD/DROP COLUMN source spans through a
dialect formatter. Its Mako wrapper explicitly delegates to SQLite. The
unchanged schema differential and all 39 new SQL cases pass on RocksDB.
The forty-second adds cached logical page-size metadata and TEMP inheritance.
Its frontend passes 161 logical models and both SQL suites. Mako now uses a
transactional format header and initializes connection metadata before lazy
schema loading. Eight native histories, leader-loss recovery and fixture import
checks pass; the existing page-size SQL regression and combined gates follow.
The forty-third adds semantic renames and is qualified at `cbade4cff`: 163 logical
models, 1,874 core tests, 24,110 native SQL cases, 644 PostgreSQL cases and four
instruction comparisons pass. Mako explicitly delegates its formatter. Focused
native, recovery, differential and 75 SQL controls pass. The combined full
two-engine qualification continues against the expanded selection.
The forty-fourth prepares cached page-size pragmas without a catalog read while
preserving the provider failure fence. The forty-fifth preserves declared object
names in catalog rows and metadata pragmas, including automatic indexes after
table renames. The forty-sixth initializes TEMP from the last requested page-size
hint. These patches are applied at tree `a62d6fb15d63024a1fa59ea57d8db4edaf47fcf9`.
The final frontend passes 168 logical models, 1,874 core tests, 24,150 native SQL
cases with 873 declared skips and 644 PostgreSQL cases. Both Mako engines pass
12 affected native histories, two opening-recovery histories and 40 new SQL
controls. The combined 2,771-case selection and complete adapter gates are running.
The forty-seventh separates per-catalog storage operations from connection-wide
reservation, savepoints and completion. A catalog handle cannot commit on its
own. The main session implements both interfaces. The prepared tree is
`5ba2e815b6f41ad0ed2396e5628bbb06e7333673`; all 168 logical models, strict Mako SQL
Clippy and seven native successor/journal histories pass. Mako also separates
catalog format and journal settings from its shared transaction owner. Attached
catalog dispatch, schema loading and lifetime handling remain in development.
Patches 0048 through 0052 add configured catalog preparation, persistent ATTACH,
per-catalog schema refresh, lazy main capture and connection-wide failure checks.
Patch 0053 adds private memory and empty-name attachments, including their schema,
rollback and journal policy. Its focused qualification passes 119 native histories
on each Mako engine, 170 logical models and strict SQL Clippy. Patch 0054 checks direct compilation before translation can change connection
settings; 18 focused native histories per engine and all 170 models pass. Full
composition remains in progress. See the
[catalog qualification](../../docs/testing/turso-sql/catalog-aliases.md).
Patch 0055 dispatches page controls and integrity checks to the selected private
attachment, reports its public non-WAL checkpoint state, and explicitly admits
main writes for change-capture records. It also records implicit cleanup before
a logical begin can yield. Its checkpoint passes 127 focused native histories
per Mako engine, 172 logical models, 50 pinned SQLite steps and strict SQL Clippy.
Patch 0056 adds logical page-count and page-limit callbacks and preserves SQLite's
integer argument conversion. FULL rolls back the failing statement when it has
a statement journal, and otherwise rolls back the transaction. The candidate
tree is `ec1189a8b147744c3522909c12978205de6f2712`. The preceding native run
exposed the missing statement-journal distinction; the corrected model compares
both rollback scopes with SQLite. The corrected candidate passes 175 models,
1,874 core tests, 24,150 native SQLite SQL cases, and 24 affected native Mako
histories per storage engine. Nine existing core ignores and 873 SQL skips remain.
Mako enforces limits through its transactional allocation ledger. See the
[capacity qualification](../../docs/testing/turso-sql/capacity.md).
Patch 0057 adds an external C open provider and handle-owned context. In that
profile every open goes through the provider, with no native-file fallback.
Patch 0058 maps an unavailable storage backend to SQLITE_IOERR. The candidate
tree through patch 0058 is `27614b9950564c6bd673eddf79f220707d80a895`. The provider's lifetime test
and eleven existing C binding unit tests pass before patch 0058. The new Mako
binding reproduces the missing I/O result code and passes three registry and
outcome-ownership tests after the correction. All 175 logical models and 1,874 core tests pass, with nine existing ignores.
Patch 0059 fixes the separate C statement error conversion. A public prepare
regression preserves the original uncertain identity and rejects work after
resolution, but reports generic error codes before this correction. Four Mako
binding ownership cases, the provider case and eleven default C binding cases
pass after it. The candidate tree is `fb27be5034e7aeb57ab85ea630017067f7c8a712`.
Native Mako C API qualification remains in progress. See the
[C binding draft](../../sql/mako-sql-capi/README.md).
Patch 0060 corrects the C argument widths of sqlite3_bind_int and sqlite3_malloc64,
and rejects allocations beyond SQLite's default single-allocation ceiling.
A separately compiled C caller reproduces two negative integers becoming positive
and a 64-bit allocation size being truncated. The corrected caller matches all
ten observations from the pinned SQLite amalgamation, including int64 controls.
The regression is shared with the standalone Mako C consumer. Four Mako binding
unit cases, one provider case, eleven default C cases and strict binding Clippy
pass. The candidate tree is `c51b1c8b4d83766e98ca23e6012a459307173b44`.
Native Mako C execution and the remaining C API contracts are still pending.
Patch 0061 preserves each C statement's execution result through reset/finalize.
Cleanup uses the core halt/reset path, so it neither evaluates unread rows nor
retries a busy write after another connection releases its lock. It still
finishes buffered RETURNING writes and reports cleanup failures. A separately
compiled C caller reproduces eleven lifecycle differences and five busy-write
differences before the fix. All 28 lifecycle and nine busy-write observations
now match pinned SQLite; the ten scalar controls also pass. Default C unit
tests, the external provider test, four Mako binding unit cases and strict
binding Clippy pass. Native-file tests now run only in the default profile,
where their open calls have the storage provider they require. The candidate
tree is `a9ae7d6061920e665d606c4def76e624db16d1c7`. The same C checks are included
in the pending native Mako consumer. See the
[C cleanup evidence](../../docs/testing/turso-sql/c-api-cleanup.md).
Patch 0064 separates C callback user-data ownership from idle compiled programs,
rejects replacement inside an executing callback, and resets a completed
statement on the caller's next step. All 108 shared C observations and 64
randomized scenarios match pinned SQLite. The frontend tree is
`5a2770e1417158c5019f99277ba5c6361196d81c`. Native Mako qualification remains
required; see the
[replacement evidence](../../docs/testing/turso-sql/c-api-function-replacement.md).
Patch 0065 stores external functions by name and argument count, retaining
deleted argument counts to block variadic fallback. C callback owners follow
the same key. All 154 shared C observations and 64 randomized scenarios match
pinned SQLite. Core 1,874, native extension 44, statement lifecycle 49 and
logical-storage 175 cases pass, alongside the binding checks. The frontend tree is
`43fe99bfa1763fd418c35ed9ed9f45be06fea026`. See the
[overload evidence](../../docs/testing/turso-sql/c-api-function-overloads.md).
Patch 0066 restarts terminal C statements on a new explicit step and applies the
short-query connection interrupt check to both storage profiles. All 178 shared
C observations and 64 randomized scenarios match pinned SQLite. Binding checks,
core 1,874, native extension 44, lifecycle 49 and logical-storage 175 cases pass.
The frontend tree is `6684695918b7cdf1d43be05b5b37d0074cb4d5bb`. See the
[step-error evidence](../../docs/testing/turso-sql/c-api-step-errors.md).
The [experimental Mako adapter](../../sql/README.md) now
uses this frontend; full SQLite compatibility remains open. See the
[implementation plan](../../docs/plans/turso-sql.md) and
[storage inventory](../../docs/testing/turso-sql/storage-boundary.md).


Patch 0071 adds callback access flags, trusted_schema and schema-expression
ownership checks. Its C consumer matches 1,770 pinned SQLite observations on
the standalone frontend. The prepared tree is
`2c1ee47f707b30b5a2f459cb64b01cb6a048c529`. Generated window inputs are marked
used, and unused scalar projection pruning follows a SQLite dialect policy.
The 833 affected window cases, broad frontend regression and full 24,150-case
Turso corpus pass, with 873 existing corpus skips. The native cached-access
matrix first hit its process timeout. Its independent scenarios now run in
smaller groups with streamed output. Both engines pass all 25 native cases,
2,706 C observations, four ownership tests and the component audit checks.
General unused-expression behavior and wider SQL/application gates remain open.

Patch 0072 extends unused-result pruning to ordered subqueries, UNION ALL,
CTEs and scheduled scalar subqueries. It combines shared CTE column demand
before materialization and preserves required sorts for window inputs, LIMIT,
explicit MATERIALIZED and order-sensitive aggregates. The candidate tree is
`b5d6ced660fc5fc6bc1e14540421a20766acb888`. Its targeted comparisons match
632 observations for rows and result codes; 22 count-only differences remain
recorded separately. The shared C fixture passes 610 exact observations on
SQLite and Turso. The full corpus, frontend regressions and packaged
library checks pass. Native Mako qualification passes on both storage
engines, with 31 fresh-process C cases and 3,316 exact observations per
engine. The 22 count-only differences and remaining compatibility and
recovery gates remain open.

Patch 0073 adds owned SQLite aggregate callbacks, per-group zeroed context,
registration metadata and allocation-sensitive error cleanup. Extension
out-of-memory errors retain SQLITE_NOMEM. Constant functions wait until first
use, while explicit per-use evaluation and PostgreSQL's prior policy remain.
The prepared tree is `2d6b4eb9d9bd62b6db029364ce11e62c8770c987`. The final binding passes
157 aggregate and 3,316 retained C observations. The unchanged core passes
24,162 SQL cases with 873 existing skips and the selected Rust suites.

Both engines pass candidate08's full 38-case native suite and 3,457 C
observations. Candidate09 fixes nine allocation-cleanup count differences in
two binding files; both engines repeat all eight aggregate cases and 157
observations, with ownership, strict Clippy, header and dependency checks.
The following window checkpoint extends this implementation. Remaining
compatibility and recovery gates stay open.

Patch 0074 adds application window registration, value/inverse operations,
fallible accumulator cleanup and statement journals for aggregate errors.
The revised frontend tree is `8ed1d505880df60aab80229667f3494f227862bc`.
It also supports synchronous callback writes, preserves finalizer visibility
before commit, and keeps logical statement marks until retained children finish.
It passes 24,162 SQL cases, the component suites including 179 logical-storage
tests, 3,473 retained C observations, 836 window observations and strict C binding
Clippy. Both Mako engines pass all 63 native C API cases and 4,309 observations,
plus ownership, header, strict Clippy and dependency checks. Each engine also
passes 305 native SQL, eight replication, eight distributed and 36 differential
cases after the transaction changes. A recursive
destructor registration discrepancy remains open in the
[window checkpoint](../../docs/testing/turso-sql/window-callbacks.md).

Patch 0075 bounds corpus task dispatch by the configured job count. The runner
reports each completion and checks fail-fast before starting a replacement.
It uses the same collection path for a file and a loaded corpus, and cancels
remaining dispatched tasks on failure. The frontend tree is
`260cc9bbfc3312fe39d66c08610a268185d2e89d`. All 313 runner tests pass, including four
execution-count and concurrency regressions. Clippy diagnostics match the
unchanged upstream baseline; its existing `collapsible_if` and `cmp_owned`
warnings are recorded. SQL processing and Mako storage code are unchanged.
See the [runner evidence](../../docs/testing/turso-sql/runner-dispatch.md).


Patches 0086–0089 add retained C BLOB handles, logical incremental BLOB I/O,
byte-preserving TEXT and BLOB reopen. Reopen repositions the original statement
without changing transaction ownership. Missing rows and wrong value types
expire the handle while preserving preceding writes. The public header declares
all six BLOB APIs. TEXT remains bytes through records, comparisons, JSON,
formatting and the C binding; Rust string conversions check UTF-8.
The resulting tree is `34e900f08fe52536ad58029c6c9ac5409ab10c06`.

The frontend passes 24,208 SQL cases with 873 existing skips, 1,884 core tests
with nine existing ignores, 184 logical models and 48 BLOB integration cases
with I/O yields. Both Mako engines pass the scoped SQL/restart checks and all 27
new C reopen modes. The complete native C regression runs remain in progress.
The [BLOB checkpoint](../../docs/testing/turso-sql/blob-raw-text.md) records their
status and the remaining compatibility and recovery work.


Patches 0090 through 0115 integrate runtime limits, expression-depth checks,
callback value ownership and compound-query fixes. Mako's SQLite dialect
delegates limited parsing, internal function lookup and trigger source spans
to the frontend. SQL length, variable, expression, metadata and value checks
preserve the relevant SQLite failure paths. The instruction allocation budget
and some schema-error positions remain incomplete.

The series also preserves readers and prepared programs across rollback,
applies callback errors to the correct statement or transaction, and retains
TEXT/BLOB buffers through scalar, aggregate and compound results. It adds
`sqlite3_result_error_code`, `sqlite3_result_value`, both zero-BLOB result
setters, `sqlite3_result_blob64`, `sqlite3_bind_blob64` and `sqlite3_bind_value`.
Rejected input cleanup and VALUES syntax diagnostics match the selected SQLite
regressions. Zero-BLOB results still allocate their bytes eagerly.

The 115-patch checkpoint reconstructed frontend tree
`0a83f22b6078b5b31b6847f94523fd5f5190e3e6`. Both native Mako engines pass the
scoped runtime, callback, reader and binding gates recorded in the
[runtime qualification](../../docs/testing/turso-sql/runtime-limits.md).
The latest binding gate has 50 checks and 17,726 C observations per engine.
The unchanged SQL frontend passes 24,464 SQL cases with 873 existing skips.
These checks do not close full SQLite compatibility or the retained native
liveness failures. The full Mako SQL corpus, broader recovery qualification
and remaining C APIs still require work.

The preceding BLOB-binding run retains one Masstree catalog-initialization BUSY
failure. The latest selection repeats every parent control, including that
case. Passing the latest selection does not establish the original cause or
close the runtime initialization issue.

Patches 0116 through 0118 add schema-helper statement tracing, retain a failed
DDL description until schema reload, and implement SQLite synchronous controls.
The 118-patch checkpoint reconstructs
`c541a2b411f03dfa6946a0368e3029d71684fb95`. A fresh replay matches all captured
frontend sources. The standalone frontend passes 24,489 SQL cases and all 727
selected integration cases. Both Mako engines pass the 45-case cache correction
and 13 synchronous cases, including 208 C observations. Original failures remain
retained. See the [synchronous qualification](../../docs/testing/turso-sql/synchronous.md).

Patch 0119 adds the opt-in logical catalog recovery-checkpoint callback. The
119-patch checkpoint reconstructs
`6be6c532dbc3f1bb76ece20c13fd287d80220a31`. All 226 logical models pass. The
composed Mako provider passes twelve native cases, 47 C observations and eighteen
selected corpus occurrences on each engine. Strict owned lint passes. The
parent full SQL result remains separate, and historical backend RPC failures
remain open. See the [checkpoint evidence](../../docs/testing/turso-sql/recovery-checkpoints.md).

Patch 0120 adds the missing public `sqlite3_busy_handler` declaration. The
maintained 120-patch series reconstructs
`e9b8d1b8a41b4451881cadfd2fe11db759669205`. Strict C/C++ consumers compile
with SQLite's exact callback type and link to both captured Mako libraries.
No Rust or runtime code changes. The [C inventory](../../docs/testing/turso-sql/c-api-symbols.md)
now records declarations for all 126 exported functions; the remaining missing
APIs and aborting stubs are still open.


Patch 0121 adds both zero-BLOB parameter APIs and retains lazy zero-filled values
through VM execution. Content reads allocate fallibly; records, extension ABI
values and serialization retain ordinary BLOB encoding. The 121-patch series
reconstructs `ac1c36c6a6529ae7359318d9adb8fc71c522192e`. The frontend passes
24,496 SQL cases with 874 skips and all 733 selected integration cases. Both
Mako engines pass 36 native cases, 13,988 C observations and six selected corpus
cases each, with strict owned lint. The [zero-BLOB qualification](../../docs/testing/turso-sql/zero-blobs.md)
retains the earlier failures and records the allocation and compatibility gaps.

Patches 0127 and 0128 integrate the retained-reader rollback correction and
fallible collation comparisons, callback lifetime and single-registration UTF-16
conversion. They preserve the shared frontend model from patches 0124 through
0126. The 128-patch series reconstructs
`f1ee91800d2c3714856ed06f7ef59ddbd80bc62f`. The frontend passes 551 selected
integration cases, 1,904 core tests, 79 C comparisons with 204 observations,
20 binding tests and 24,496 SQL cases with 874 existing skips. Composition passes
270 logical/model and 12 C API/model cases. Allocation checks cover both Sorter
paths, six journal failures and both UTF-16 callback buffers. Native collation
qualification, the original reader restart RPC deadline, multiple collation
encodings and custom schema/index collations remain open. See the
[collation evidence](../../docs/testing/turso-sql/collations.md).

Patch 0129 keeps collation registrations separate by text encoding, caches
fallback selection during preparation and invalidates aliases when their source
changes. An unchanged UTF-8 built-in retains its table/index behavior when an
unused UTF-16 registration changes. The 129-patch series reconstructs
`de2b4e9e3b348b2de20973fccf76192a1b689150`. It passes 148 focused C comparisons,
270 logical/model tests, 12 frontend C API/model tests, 20 binding tests and
1,900 core tests with nine existing ignores. Production adapter and C API mock
tests pass, including the new built-in schema/index regression. Custom schema
and index collations and native collation qualification remain open.


Patch 0130 stores schema collation names without connection callbacks and binds
private compilation metadata to each connection's registrations. It adds custom
table/index collations, DDL validation and REINDEX name resolution. The 130-patch
series reconstructs `88e8c8556dfad784080e0d6483eb2623672bf75c`. All 83 prior
collation cases and 24 new DDL cases pass through the production adapter mock.
Four of six connection/reload cases pass; two still require SQLite's persistent
index disabling after a missing collation. The final source passes 270 logical
models, twelve frontend C API/model tests, 1,910 core tests with nine existing
ignores, twenty binding tests and strict binding lint. Native collation
qualification remains open. See the [schema-collation record](../../docs/testing/turso-sql/collations.md#connection-specific-schema-collations).


Patch 0131 keeps disabled-index planning state per connection and loaded index
object. Schema reload clears it; callback registration and unrelated local DDL
do not. Compilation retries with remaining access paths and preserves SQLite's
count and unique lookup exceptions. The 131-patch series reconstructs
`d7f0960f4687c24591fffcde1d825513b621b63b`. All 137 C model comparisons match
SQLite, including 24 new cases and the two failures retained at patch 0130.
See the [disabled-index evidence](../../docs/testing/turso-sql/collations.md#disabled-index-planning-state).
The final tree also passes core, binding, logical-model, production-adapter
model and lint checks. All 24 new comparisons pass on standalone Turso. Native
Mako collation qualification remains separate.

Patch 0133 requires registered locale names in SQLite C handles, resolves
compound ordering through the application registry, and supports custom
collations in DISTINCT through a temporary ordered index. REINDEX retains
registered-name lookup after comparator removal. Core users can retain the
implicit ICU extension; Mako disables it on its connections. All 222 C mock
comparisons and 299 affected SQL corpus cases pass. See the
[locale/DISTINCT checkpoint](../../docs/testing/turso-sql/collations.md#locale-registration-and-custom-distinct).
The shared frontend model also propagates comparison errors without partially
removing rows. Its 279 logical tests, nineteen C API/model tests and 307 corpus
cases pass. The 133-patch series reconstructs
`0dc28cba2a1c11994571e4acb4febcda734533ac`.

Patch 0134 adds UTF-16 v2/v3 statement preparation through the existing SQL
pipeline, preserving tail-pointer accounting, SQL length limits and automatic
schema reprepare. Sixteen standalone and production-adapter mock comparisons
match SQLite across 192 observations. Allocation failure, callback reentry,
guard-page bounds and C/C++ declarations pass. The 134-patch series reconstructs
`62b0e78f994d5d34a03f8c2725ef8ca7c0bbcea3`. UTF-16 database encoding, legacy
preparation and lossless malformed SQL input remain open. See the
[preparation evidence](../../docs/testing/turso-sql/prepare16.md).

Patch 0135 routes auto-vacuum policy and incremental reclamation through the
logical catalog. Incremental steps return zero-column rows, preserve completed
work on reset, and participate in rollback. Mako supplies the persistent policy
and allocation ledger. All 251 selected logical and 1,900 core tests pass; the
production adapter passes 18 model tests and six two-engine restart histories.
The 135-patch series reconstructs
`6280aa571e7dae1ccf02fa23cf8fb7a4acb3d78a`. Logical `VACUUM` remains pending.
See the [auto-vacuum evidence](../../docs/testing/turso-sql/auto-vacuum.md).


Patch 0143 adds incremental backup for logical catalogs with resumable imports,
lease-free source identities and scoped destination writer reservations. The
143-patch series reconstructs `e1e43e777cec52b6b6dfc5f0a38d280c05f370ca`.
Eighteen C API model cases and two fresh native Mako histories pass. Local source
updates, native/TEMP endpoints and bounded large-record I/O remain open. See the
[backup checkpoint](../../docs/testing/turso-sql/catalog-transfer.md#incremental-logical-backup-checkpoint).

Patch 0144 preserves backup progress after certified local source commits. Its
optional change observer requires a continuous chain of snapshot identities.
The backup refreshes copied records without releasing destination ownership;
foreign changes restart the import. Source WAL rollback notification and retained
source provenance remain open, along with native/TEMP endpoints and bounded I/O.

Patch 0145 adds explicit backup restart notifications and distinguishes rewind
of a transaction-start savepoint from ordinary savepoint undo. Source restarts
cancel the import inside the existing destination transaction. The 145-patch
series reconstructs `71a08d297356baf46ca5a69ff82f79bd673dcf2a`. The production
adapter passes 26 backup model cases and four native histories at this checkpoint.

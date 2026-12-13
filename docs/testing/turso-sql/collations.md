# Custom collation compatibility

Patches 0128 through 0130 implement callback lifetime, comparison error propagation,
UTF-16 conversion, separate registrations by encoding and connection-specific
schema/index collation resolution. The focused checks below pass except for two
retained missing-collation index-disabling cases. Native Mako qualification and
missing registration and collation-needed APIs remain open.

The initial comparisons below use the immutable library from
`sql-writer-callback-after-01.json`, plus pinned SQLite 3.50.4 release and debug
libraries. Those failures remain recorded separately from the corrected draft.

SQLite selects among collation implementations by text encoding. Registration
also controls when the old callback's destructor runs. Failed registration does
not transfer ownership to SQLite. The contract is documented in
[SQLite's collation registration reference](https://sqlite.org/c3ref/create_collation.html).
Its separate [collation-needed callback](https://sqlite.org/c3ref/collation_needed.html)
allows an application to register a missing collation during preparation.

## Captured results

| Comparison | SQLite release and debug | Candidate |
|---|---|---|
| Initial encoding matrix | 36 cases agree | All 36 abort during `PRAGMA encoding` setup |
| Default UTF-8 database, 12 encoding flags | 36 observations agree per library | Two cases match; ten differ |
| Replacement/deletion with no prepared statement | Both cases agree | Both match |
| Replacement/deletion with an idle prepared statement | Old destructor runs during registration | Destructor waits until the old program is discarded |
| Replacement/deletion with an active statement | Both return `SQLITE_BUSY` | Both return `SQLITE_OK` |

The first matrix's setup failures are not evidence about callback encoding.
The follow-up removes that PRAGMA setup and reaches registration for every flag.
UTF-8 flags `1` and `257` match the reference. The candidate incorrectly accepts
the six invalid flags tested. It also passes UTF-8 bytes to callbacks registered
with UTF-16LE, UTF-16BE, native UTF-16 and aligned native UTF-16. The fixture checks
callback byte lengths, embedded NULs, alignment, registration errors and ownership.
Its text samples are ASCII; broader Unicode conversion tests remain required.

The lifecycle comparison has six cases and eighteen observations per library.
Both cases without a prepared statement match. Four cases with prepared or
active statements differ. The candidate also leaves the prior `SQLITE_ROW`
diagnostic visible after accepting replacement of an active collation.

## Evidence and next work

`sql-collation-contract-before-01.json` retains the original 42-case comparison,
including the 36 setup assertions. `sql-collation-encoding-before-02.json` records
the separate twelve-case follow-up. `sql-collation-contract-audit-01.json` verifies
the fixture, library, executable and output hashes, reference agreement and every
recorded mismatch. The audit succeeds at checking evidence and explicitly
records compatibility failure. The [manifest](collations-logs.sha256) records
these immutable records.

Implementation must preserve distinct registrations by encoding, convert callback
arguments with allocation-error propagation, reject replacement while a statement
is active, and release old application contexts at SQLite's registration boundary.
Callback reentry must not run while the binding's diagnostic mutex is held.
The plain and UTF-16 registration APIs and both collation-needed APIs are also
missing. Tests must cover indexes, schema reload, prepared-statement invalidation,
multiple encodings, Unicode, callback reentry and connection teardown. Native
qualification on both Mako engines follows the standalone comparison.

The current core comparator returns an infallible ordering. UTF-16 conversion
therefore needs an explicit error path before it can safely allocate callback
arguments. The current ownership model also retains callback contexts through
compiled programs. Both constraints need implementation work; accepting a flag
alone would not satisfy the contract.

## Lifetime correction draft

A further fixture calls back into the database from the old collation's
destructor. It reads the diagnostic, queries using the old collation, or registers
another collation. Each action runs during replacement and deletion, with and
without an idle prepared statement. SQLite release and debug agree on all twelve
cases and 36 observations per library. The captured candidate times out in all
six cases without a prepared statement. Its other six cases run the destructor
too late and differ from SQLite. `sql-collation-reentry-before-01.json` preserves
every result at the original 30-second bound.

The independent `/build/turso-collation-lifetime-draft` now gives C registrations
their own callback ownership. It rejects replacement while a statement is active
and invokes the old destructor before changing registration, outside internal
locks. The old callback stays visible to queries inside the destructor. An atomic
flag prevents a later compiled-program drop from invoking that destructor again.
The draft also clears the connection diagnostic on successful registration.
Its runtime behavior was unqualified at this preparation checkpoint.

The public declaration now uses the actual comparator and destructor types.
Both C and C++ reject the previous declaration and accept the corrected one.
The first fixture compile exposed the missing `SQLITE_UTF16_ALIGNED` constant;
the corrected header declares its reference value, 8. All three maintained C
fixtures then pass strict syntax checks. Declaring this constant does not
implement UTF-16 callbacks.

The Tcl consumer also needed its obsolete callback casts removed. Strict
compilation exposed five existing scalar-callback and BLOB output-pointer type
errors. Correcting those types makes the actual Tcl source pass strict syntax
compilation. The Tcl development package was downloaded into isolated artifacts,
checked against its package hash and extracted without installation. No Tcl
runtime result is claimed.

`sql-collation-lifetime-preparation-audit-01.json` verifies the reference failures,
initial draft and header correction. It records that runtime qualification is
pending. `sql-collation-lifetime-consumer-edit-01.json` records the subsequent Tcl
type correction, and `sql-collation-tcl-headers-02.json` verifies its compilation.
The original failed header and Tcl checks remain retained.

The serialized queue waits for the reader delivery job and requires the reader
Rust regression gate to pass. It will copy that correction into the independent
collation draft, then compare 21 C cases and 74 observations and run the 18 binding
tests plus strict binding lint. The cases cover UTF-8 lifetime, destructor reentry
and raw callback controls. Encoding selection, UTF-16 conversion, allocation
failures, the missing APIs and native Mako coverage remain required work.

## Schema and index coverage

Fourteen further cases replace, delete and register a collation again while
retaining an idle or previously executed statement. They cover table scans,
secondary, unique, expression, partial and TEMP indexes, and WITHOUT ROWID
tables. Each context stays allocated after its destructor but records any later
callback use. This detects stale calls without relying on freed memory.

Both SQLite reference builds agree on all 84 observations. The captured candidate
rejects every initial table definition containing the custom collation. A second
fixture removes that column declaration from the six rowid table forms and keeps
explicit index collations. Its two scan cases reach execution and show delayed
destruction during replacement and deletion. Neither observes a stale callback.
The other twelve cases stop at unsupported custom schema or index collations.
They provide no evidence about indexed callback lifetime.

`sql-collation-index-lifetime-before-01.json` and
`sql-collation-index-lifetime-before-02.json` preserve both comparisons and all
setup failures. The second fixture is maintained in the independent draft.
Custom schema collations need connection-specific name resolution and ownership
through schema reload, index operations and registration changes. Removing the
current rejection alone would not establish those contracts.

## Comparison errors and sorting

The independent `/build/turso-collation-encoding-draft` now contains sorting and
heap operations with error-returning comparators. Sorting first orders an index
vector, with original positions breaking ties, then moves records after all
comparisons succeed. Heap operations determine their move path before changing
values. An allocation or comparison error leaves the existing values in their
original order. The index sort uses heapsort; its performance still needs review.

Eight standalone Rust tests pass, including stability, ownership, every tested
comparison failure, interleaved heap operations, comparator panic and allocation
failure. Three deliberate defects fail the tests as required. The Sorter draft
uses these helpers in its memory sort, chunk sort and merge heap. Its current
record comparisons still return an infallible ordering. Fallible UTF-16
conversion and propagation through the other comparison consumers remain open.

Two maintained allocator tests also compile against the captured original core.
Both original sorting paths abort when their next allocation fails. Each test
starts with 8,192 records and will require the corrected implementation to return
`OutOfMemory` while preserving every record and stable ties. The first fixture
build failed because it matched an unboxed error. That failure remains retained;
the corrected fixture reaches both expected aborts. These are component tests,
not evidence that SQL transaction cleanup handles every allocation failure.

The draft also rejects invalid collation encoding flags before taking callback
ownership or replacing an existing registration. It follows SQLite's low-byte
conversion. Valid UTF-16 callbacks still need their encoding implementation.

`sql-fallible-compare-01.json` records the helper tests and negative controls.
`sql-sort-allocation-before-01.json` records the initial standard-sort allocation
probe. `sql-sorter-allocation-before-02.json` records both actual Sorter aborts;
its predecessor retains the fixture compile failure.
`sql-collation-validation-edit-03.json` identifies the current draft, and
`sql-fallible-sorter-preparation-audit-01.json` verifies these records, source
hashes and qualification scripts. The audit does not qualify frontend behavior.

The new serialized queue requires the lifetime gate to pass before composing its
reader correction. It then runs the corrected allocator tests, 548 integration
cases, 1,901 core tests with nine existing ignores, 29 C cases with 104
observations, 18 binding tests, strict binding lint, the PostgreSQL build, six
journal allocation faults and the existing core lint comparison. The unchanged
24,496-case standalone SQL selection follows. Native qualification, indexed
collations, encoding conversion and the missing APIs remain required.

`sql-collation-source-metadata-01.json` annotates two earlier edit records whose
finish timestamps were inherited from their parent. Their hashes establish edit
order; those timestamps cannot establish elapsed durations. The original records
remain unchanged.

## Propagating comparison failures

A further independent draft, `/build/turso-collation-utf16-draft`, adds a native
collation callback that returns an error. Existing external C callbacks retain
their registration path. Comparison results now pass through value and record
comparisons, predicates, scalar and aggregate functions, Sorter memory and chunk
comparisons, merge heaps, hash equality and the fallible MVCC callers. Sorter
records no longer implement infallible ordering traits. A chunk record's decode
error also propagates instead of supplying an equal ordering.

Ordered-set mode and discrete percentile sort references to their buffered
values and copy the selected result fallibly. The SQL-function benchmark's
comparison helper uses the new return type. This initial source draft had not
passed a frontend build; the subsequent qualification is recorded below.

Three new core tests check error propagation, comparison short-circuiting and
the existing callback's signed ordering. Two native integration tests exercise
fourteen read statements and partial INSERT, UPDATE and DELETE failures, using
both pager and MVCC databases. The read tests fail the first and last comparison
and include JOIN and IN. The write tests check autocommit and explicit
transactions, unchanged rows after failure, and subsequent writes. A logical
provider test checks the same partial-write rollback. The fault helper is shared
through the common test module so the separate logical allocation-test binary
can include it. The initial preparation record did not build or run these tests.

The queue follows successful Sorter qualification. It combines the reader tests
and new logical test only after verifying both edits are appends to their common
base. It then runs 551 unique integration tests, 1,904 core tests with nine
existing ignores, the Sorter allocator tests, the 29-case C comparison, binding
tests and lint, PostgreSQL and SQL-function benchmark compilation, six journal
allocation faults, core lint and the unchanged standalone SQL selection.

`sql-collation-fallible-tests-03.json` identifies the current source.
`sql-collation-fallible-preparation-audit-01.json` verifies its hashes, parses
the changed Rust files and checks the queued scripts. It does not establish
type correctness or runtime behavior. The C binding and its encoding behavior
are unchanged from the preceding validation draft.

Native MVCC index ordering still has infallible `Ord` and `Eq` implementations,
and the logical test model still sorts index entries with an infallible
comparator. Those boundaries remain unresolved. Custom schema and index
collations, callback ownership across schema reload and multiple-encoding
selection still require implementation and qualification. The subsequent UTF-16
conversion work is described below.

## Qualified comparison and encoding draft

The error-returning comparison implementation passes 551 integration cases and
1,904 core tests, with nine existing ignores. Both previously aborting Sorter
allocation cases now return `OutOfMemory` and retain all 8,192 records. The
29-case C lifetime/validation selection passes all 104 observations. Eighteen
binding tests and strict binding lint pass. PostgreSQL and SQL-function benchmark
compilation, six logical journal allocation failures, and the unchanged
104-diagnostic core lint comparison also pass. The benchmark's first command
omitted its required `bench` feature; the corrected command passes without a
source change or repetition of the other successful checks.

The first partial-write regression had an incorrect expectation: it required
an explicit transaction to abort for every comparison OOM. The pinned SQLite
amalgamation marks a real allocation failure during the third comparison.
All six reference histories return `SQLITE_NOMEM` and restore the failed
statement's effects. The explicit INSERT uses a statement journal and retains
the earlier row and transaction; the tested UPDATE and DELETE abort their
transactions. The corrected test checks the actual surviving row, transaction
state, and unchanged source rows. No production rollback behavior was changed
to satisfy the old assertion.

A new C fixture captures the bytes delivered to callbacks for UTF-8, UTF-16LE,
UTF-16BE, native UTF-16 and aligned native UTF-16 registrations on a UTF-8
database. Its ten inputs include supplementary characters, embedded NULs, empty
text, isolated continuation bytes, overlong and truncated encodings, surrogates,
noncharacters and out-of-range code points. SQLite release and debug agree on
all 50 cases. The previous draft matches only the ten UTF-8 cases.

The corrected binding uses an aligned `u16` buffer and fallible reservation for
each UTF-16 argument. Its decoder follows SQLite's malformed-byte behavior,
which differs from Rust's lossy UTF-8 decoder. It reserves both buffers before
calling application code and propagates allocation failure through the new
comparison-error path. All 50 cases now match the reference. Together with the
lifetime and validation controls, 79 C cases and 204 observations pass. All 20
binding unit tests and strict binding lint pass.

A Rust test exercises the public C API while failing the left or right buffer's
allocation. It first fails on the original implementation because that
conversion allocation never occurs. The corrected implementation returns
`SQLITE_NOMEM`, never calls the application comparator, releases the statement,
and successfully executes a subsequent comparison. The conversion helper also
has independent Unicode and malformed-text unit tests with reference values
captured from SQLite callbacks.

The current source is `sql-collation-utf16-edit-01.json`. The immutable export
contains 31 changed or added files relative to the qualified reader candidate.
It applies to the 126-patch frontend plus its reader correction without modifying
the shared model. All 270 composed logical/model tests and 12 C API/model tests
pass. The full standalone SQL selection passes 24,496 cases with 874 existing
skips. Patches 0127 and 0128 are installed; full series reconstruction produces
`f1ee91800d2c3714856ed06f7ef59ddbd80bc62f`, and every captured source hash matches.
The first integration preflight counted a series comment as a patch and stopped
before changing source. The corrected preflight counts only patch entries.
The installed production adapter passes eight SQL tests, five C API/model tests,
the unchanged 352-case SQL slice and strict owned lint. The C API/model selection
includes ordering stored Unicode text with all four UTF-16 registration flags.
The corpus execution takes 5.29 seconds after compilation. These checks use the
production adapter and logical trees over the KV `MemoryBackend`.

This work does not implement multiple registrations under one name, UTF-16
database encodings, custom schema/index collations or the missing APIs. Native
Mako, indexed callback lifetime and the remaining infallible comparison
boundaries still need qualification or implementation.

## Separate registrations by encoding

Patch 0129 keeps UTF-8, UTF-16LE and UTF-16BE registrations for each name.
Preparation selects the UTF-8 implementation or caches a fallback, preferring
UTF-16BE to UTF-16LE. Adding an implementation preserves a cached choice.
Replacing its source destroys the original application context and invalidates
aliases and idle statements. Replacing only an alias preserves its source owner.
Adding an unused encoding is allowed with an active statement; replacing an
occupied slot returns BUSY. Null-comparator ownership follows SQLite's overwrite
and close behavior. Application callbacks and destructors run outside the
registry's locks.

The first 57-case comparison found 36 differences from both SQLite reference
builds. The corrected registry matches all 57. Twelve additional cases then
exposed a regression: changing an unused UTF-16 registration made an unchanged
built-in UTF-8 collation appear custom to schema validation. The preparation
selector now returns the original built-in in that case. All twelve table/index
controls pass. This preserves existing built-ins; it does not remove the guards
on custom schema and index collations.

The combined 148 C cases match 569 SQLite observations. All 20 binding unit
cases and strict binding lint pass. The focused frontend model suites pass 270
logical cases and 12 C API cases. Core tests pass 1,900 cases with nine existing
ignores. These counts describe the actual commands and feature sets recorded in
`sql-collation-registry-c-02.json`, `sql-collation-registry-model-01.json` and
`sql-collation-registry-core-01.json`; they are not a new full SQL corpus result.
The 129-patch series reconstructs
`de2b4e9e3b348b2de20973fccf76192a1b689150` and matches every captured frontend
source hash.

The failed build using a private `TextCollation` module path is retained as
`sql-collation-registry-build-02.json`. The corrected public re-export builds in
`sql-collation-registry-build-03.json`. The production-adapter regression first
encountered an overwritten shared C-library build artifact. Rebuilding only the
C binding reached the expected old-frontend failure in
`sql-collation-registry-adapter-before-02.json`: an unused UTF-16 BINARY
registration rejects CREATE TABLE. Neither preparation failure is treated as a
runtime compatibility result.

The installed production adapter passes all eight model cases and all six C
API/model cases, including every combination in the new table/index regression.
Its unchanged 352-case SQL slice passes in 6.09 seconds including process
startup, with 6.02 seconds reported by the runner. Strict owned-code lint passes.
`sql-collation-registry-adapter-01.json` records this engine-free check. Native
collation qualification remains separate.

The external C model runner now compares the registration and index-lifetime
fixtures through the production adapter. All 69 registration cases and both
table-scan lifetime controls pass. The twelve custom schema/index cases still
fail at their unsupported definitions. The 83 cases take 2.65 seconds of model
execution. `sql-capi-model-fixtures-collations-01.json` and its fixture manifest
preserve every result; these failures are not filtered out of that run. See the
[model runner](model-development.md#external-c-fixtures-over-the-production-adapter)
for the supported registration-only command and the complete diagnostic suite.


## Connection-specific schema collations

Patch 0130 retains names in loaded schema metadata and binds
private table and index copies to the preparing connection. Looking at schema
metadata does not cache a UTF-16 fallback. Compilation selects that fallback
when a comparison or index cursor needs it. Rowid-table reads that do not
compare the declared text can proceed without a registration. New table,
constraint, index and added-column definitions still validate their collation
names. `REINDEX` resolves application collation names through the connection.

All 83 existing registration and index-lifetime C cases now pass through the
production SQL adapter over `MemoryBackend`. This includes the twelve cases
that previously failed at custom schema/index definitions. The first draft
matched the standalone frontend and model on this selection. Six further DDL
failures exposed missing validation of table constraints and added columns,
and missing preparation of UTF-16 WITHOUT ROWID primary keys. Adding REINDEX
checks produced 22 failing cases in the 24-case DDL matrix before correction;
all 24 pass after correction.

The new connection fixture checks ordinary tables, secondary indexes and
WITHOUT ROWID primary keys, with two custom names. It opens a second connection
without the registration, then registers its own callback, deletes it, closes
the creator, and reopens the catalog. The ordinary-table and secondary-index
cases match SQLite, including callback ownership and schema reload. The two
WITHOUT ROWID cases still differ after a missing-collation planning failure.
SQLite disables that index until schema reload, even after registration. The
draft instead makes it usable after registration. The pinned reference's
`sqlite3KeyInfoOfIndex` sets `bNoQuery` in this situation. This remains required
compatibility work; the fixtures are not skipped or changed to accept it.

The complete 113-case comparison reports 111 passes and those two failures in
3.59 seconds of model execution. `sql-schema-collation-model-c-02/manifest.json`
contains the observations and source/library identities. The production
adapter's eight Rust cases and six C API/model cases also pass. Native Mako
collation qualification remains separate.

The failed initial model connection-fixture run used the wrong argument order.
Its reference modes therefore all parsed as zero, and model opens failed. The
fixture now validates its mode argument and uses the runner's mode/path order.
`sql-schema-collation-model-connections-01/setup-error.txt` records that failure;
its observations are not compatibility evidence. The corrected run is `-02`.
An earlier adapter build also encountered the known unhashed C-binding artifact
collision. Rebuilding the binding after switching source paths resolved it;
no dependency cache was cleared.

The 130-patch series reconstructs
`88e8c8556dfad784080e0d6483eb2623672bf75c`. The final source passes 270 logical
model tests, twelve frontend C API/model tests, 1,910 core tests with nine
existing ignores, twenty binding tests and strict binding Clippy. The core
and binding tests were run together, so their feature selection differs from
the earlier standalone 1,900-case core command. The initial compile errors and
all failed comparisons remain in the evidence records.

The unchanged 352-case production-adapter SQL slice also passes on patch 0130,
with 5.17 seconds reported by the runner and 6.00 seconds including process
startup. The patch series verification matches the exported tree. Mainline was
fetched at this checkpoint; `5f36c3724663a60540a3df29ffc55f6249da082b` was already
an ancestor, so no merge was required. The [evidence manifest](collations-logs.sha256)
includes the unsuccessful builds and fixture setup, the before/after comparisons,
component checks and exported source identities.


## Disabled index planning state

Patch 0131 matches SQLite's persistent planning failure after an index needs an
unregistered collation. The state belongs to the connection and the loaded index
object. It uses weak references, so it neither retains old schema objects nor
changes the catalog shared with another connection. An unrelated local DDL can
copy the schema container without clearing the index's state. Replacing the
index object on reload or recreation clears it. A planning failure does not
itself force a schema refresh. Registering a callback later leaves the index
disabled for ordinary planning, but writes still maintain it.

Preparation retries after disabling the affected index, within SQLite's
25-retry limit. The optimizer retains SQLite's count and single-table unique
lookup exceptions. A forced index prevents the unique lookup shortcut.
`NOT INDEXED` still permits secondary indexes on WITHOUT ROWID tables.

All 137 C cases match the pinned SQLite reference through the production SQL
adapter over `MemoryBackend`, in 5.11 seconds of model execution. The 24 new
cases cover ordinary and unique secondary indexes, WITHOUT ROWID primary keys
with and without another index, each registration encoding, connection isolation,
count, point and range queries, hints, writes, local and peer DDL, schema reads,
and reopening. All 24 fail on the previous frontend. The two failures retained
in patch 0130's connection fixture now pass.

The first implementation cleared state on any schema-container replacement.
Twelve new cases exposed its premature reset after DDL. Binding state to the
index object and separating planning errors from schema lookup retries fixed
those cases. Expanded tests then exposed the unique lookup and NOT INDEXED
exceptions. These failed comparisons and a compile error remain in the evidence;
no fixture expectations were changed to accept the implementation's output.

The 131-patch series reconstructs
`d7f0960f4687c24591fffcde1d825513b621b63b`. Native Mako collation qualification
and attachment-specific checks remain open. The existing frozen reader restart
failure is unchanged. Mainline `5f36c3724663a60540a3df29ffc55f6249da082b` was
already an ancestor at this checkpoint, so no merge was needed.


The first core check passed 1,909 behavioral tests but rejected the size of the
new retry error. Its name now uses `Box<str>` without spare string capacity,
keeping the existing 40-byte error bound. The corrected source passes all 1,910
core tests and twenty binding tests, with the same nine existing core ignores.

The corrected frontend also passes all 270 logical-model tests and twelve
frontend C API/model tests. The logical tests took 26.19 seconds; the complete
record includes compilation separately. The component census is unchanged.

The final build passes all 137 production-adapter C comparisons, covering 977
observations in 5.11 seconds, plus eight adapter and six C API/model Rust tests.
All 24 new C cases also match SQLite on standalone Turso. Strict binding Clippy
passes. `sql-disabled-index-integration-01.json` binds these checks to the final
source tree. No native Mako service was started for this batch.


## Collation registration and factory APIs

The next patch adds `sqlite3_create_collation`, `sqlite3_create_collation16`,
`sqlite3_collation_needed` and `sqlite3_collation_needed16`. Preparation asks the
connection's factory for an unavailable collation after releasing compiler
locks. The callback can register a comparator, replace its factory, or prepare
and execute nested SQL. The C API retains its owner and restores the previous
engine callback when the admitted call ends. Reentrant preparation tracks its
own requested names, so a declined request terminates without recursive retry.

Factories take precedence over UTF-16 comparator fallback and locale-name
lookup. Explicit SQL preserves the requested name's spelling; schema checks
use the stored name. Reading schema metadata alone does not invoke a factory.
UTF-16 registration names support native order, byte-order marks and unaligned
input. Registering a factory preserves the connection's existing diagnostic.
SQLite can invoke a newly installed UTF-16 factory immediately after a UTF-8
factory replaces itself; the implementation preserves that order.

All 76 new C cases and all 137 existing collation cases match pinned SQLite
through the production adapter over the KV model. The new cases cover valid
and invalid encoding flags, factory refusal and replacement, nested queries
and DDL, UTF-16 names, attached schemas, secondary indexes and WITHOUT ROWID
primary keys. The previous library lacks all four exports and fails the
retained 72-case baseline. Expanded comparisons exposed locale-name lookup
and name-casing differences; those failures pass after correction. Strict C11
and C++17 consumers accept the public declarations, and the model library
exports all four symbols.

These results do not qualify UTF-16 database storage or native Mako recovery.
The comparison encoding remains UTF-8, including requests delivered through
the UTF-16-name callback API. Native collation integration remains open.

The 132-patch series reconstructs
`d2b8854018781afacb020ff769c8fbd55ed443ce`. The final library passes all
213 comparisons with 1,331 observations in 7.41 seconds of model
execution. All 76 new cases also pass on standalone Turso. Component checks pass
1,910 core tests with nine existing ignores, twenty binding tests, 270 logical
models, twelve frontend C API model tests and fourteen production adapter/C API
model tests. Strict binding lint passes. `sql-collation-factory-integration-01.json`
binds these results to the exported source. Mainline was already included;
no Mako service was started. Locale auto-loading without a factory remains an
upstream extension that needs SQLite compatibility work.

## Locale registration and custom DISTINCT

Patch 0133 requires application registration for locale-like names on the
SQLite C API and Mako SQL connections. Previously, names such as `en` and
`fr-FR` silently selected an ICU comparator. This could also make a reopened
connection read a custom index using a different ordering. Core embeddings
retain the ICU extension by default and can disable it per connection.
Changing that policy invalidates prepared statements. Schema-only reads still
work without a comparator; comparisons require registration.

Compound SELECT ordering now resolves the application's comparator through
the same lookup as ordinary ordering. `REINDEX` recognizes a registered name
after its comparator has been removed and matches indexes by collation name.
An actual index rebuild still requires an implementation.

Custom collations now work with SELECT DISTINCT and distinct aggregate
arguments. Ordered input compares adjacent keys. Unordered input uses an
execution-local ordered index, because an arbitrary application comparator
does not provide a compatible hash. This preserves mixed numeric/NULL/blob
keys, multi-column keys, repeated groups and correlated subqueries. Comparison
errors propagate through both paths.

All nine new C cases fail against patch 0132 and pass after these changes.
They cover three locale names and UTF-8/UTF-16LE/UTF-16BE comparators with table
and indexed scans. The complete 222-case selection matches SQLite across
1,496 observations in 8.70 seconds of model execution. The original locale
fixture also exposed the DISTINCT refusal and deleted-name REINDEX mismatch;
the intermediate failed comparisons are retained.

The affected checks pass 279 logical model tests, seventeen collation core
tests, twenty C binding tests, nineteen frontend C API/model tests, nine
production adapter tests and six production C API/model tests. All 299 cases
in the DISTINCT, COLLATE, REINDEX and compound-ORDER-BY SQL files pass through
the production adapter mock in 7.36 seconds. Strict binding and owned SQL
lint pass. The initial focused logical invocation selected zero tests because
its exact filter omitted the module; the corrected invocation runs and passes
the new comparison-error test. That zero-test run is not qualification.

Expanding that test to an indexed DISTINCT scan exposed an `unwrap` in the
frontend test backend's comparator. The backend now propagates decoding and
comparison errors through sorting, cursor movement, inserts and deletes. It
finishes comparisons before removing rows. The original panic is retained;
the corrected case and a cursor-state regression pass. The counts above
include six reused fallible-sort/heap tests and the new cursor regression.
Six statement-mark allocation-failure checks also pass. This backend change
does not alter the production adapter's MemoryBackend or its C comparisons.
The updated frontend model passes 307 affected and smoke corpus cases in
65.13 seconds. Its whole-image operations make the 3,000-row duplicate-spill
case take 61.91 seconds; the production-adapter model remains the faster path
for that workload.

The integration collation selection passes eighteen cases and finds a stale
typed-value test that expected an internal sorter sequence comparison. Ordered
compound queries now merge their inputs. The corrected test requires no text
comparison and checks that numeric 9.5 sorts before 10; it passes on a focused
rerun. The remaining eighteen results are reused because production code did
not change. Earlier tests that rejected custom schema collations or DISTINCT
now verify supported results.

All 213 cases in the preceding 132-patch collation batch pass on RocksDB,
using unchanged captured binaries and inputs. Native qualification remains
incomplete on Masstree. A second run passed 25 unattempted cases before catalog
initialization returned an unknown outcome with saved Commit and a participant
completion RPC deadline. No SQL observations ran in that failed case. The
original history and a verified copy are frozen. Read-only decoding finds six
CRC-valid journal entries, including coordinator Commit/Complete and the
peer's PrepareWriter. SST data and live RPC events were not inspected; the
transport failure's cause is still unknown. Passing fresh attempts do not
close either retained startup failure. UTF-16 database encoding and the wider
SQLite compatibility/recovery gates remain open.

The [evidence hashes](locale-distinct-logs.sha256) identify the comparisons,
component checks and preserved native failure.
The 133-patch series reconstructs `0dc28cba2a1c11994571e4acb4febcda734533ac`,
matching the tested installed source.

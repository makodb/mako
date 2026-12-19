# Catalog alias transaction checkpoint

Both transaction components can bind independent catalog views to one existing
STO frame and locally adopt one as a writer. This is a prerequisite
for SQLite ATTACH behavior. Runtime writer routing and distributed adoption
certification are still required.

## Ownership and admission

RocksDB's `Transaction::bind_catalog_view` and Masstree's
`Participant::bind_catalog_view` retain a bounded native view. Distinct
captures of the same table and prefix remain independent; clones of a capture
reuse its alias. A handle belongs to one transaction, and binding is bounded by
the existing 128-view budget. The caller must already have certified the
distributed cut and must retain routing and transaction authority.

`adopt_catalog_writer` checks the catalog publication marker and pending native
writers. A changed snapshot returns `SnapshotChanged`; a pending writer or a
second writable alias of an overlapping scope returns `WriterBusy`. These
refusals leave the original observations and other aliases intact. Local
admission is not a distributed writer certificate.

Alias-specific row and range items live in the original STO frame. The alias
handle retains a view and admission state, with no separate row ledger. A
read-only alias validates its retained view's lifetime. Writer adoption
activates native row and absence validation for that alias's existing and later
observations. An old read-only alias can coexist with a newer writable alias.

Every physical row uses its original native lock identity. On RocksDB, all
writable scans share one physical scanner lock and exact shared lock object. Their
predicates use catalog publication generations, so a commit to another catalog
does not stale the scan. The physical scanner is still conservative across the
database. Ordinary KV scans retain their original global predicate even when a
catalog scan already requested that lock. Ordinary KV reads remain required;
overlapping ordinary and alias writes are refused before effects.

Writes, private scan overlays, sealed redo and installation checks all derive
from STO-owned intents. Reads retain their original row timestamps, including
tombstones. Range dependencies include tombstones and rows omitted by the page
limit. Key scope, row count and byte limits apply before returning results.
Rollback discards private intents. Abandoning submitted writes fences the
RocksDB database, and checkpoint replacement invalidates its old aliases.

## Masstree ownership

Masstree keeps every write in the original native Row item. The existing
injective direct-lock contract, native row locks, retained participant phases,
redo enumeration and installation continue to use that item. A third Table
resource holds only bounded alias bindings and point/range observations. It
does not stage writes or acquire locks. The original absence and row resources
remain responsible for ordinary KV operations.

Read-only points retain native value handles at their physical cut. Adoption
activates their original row version or exact absence predicate. Writable
points obtain private values from canonical intents while retaining the base
timestamp. Writable scans walk native rows and overlay canonical intents in
their scope; read-only scans ignore those private values. The scan walks the
full requested interval for its HLC dependency, including omitted rows and
tombstones, within the native chunk and physical-record budgets.

Scoped scan validation requires unchanged publication and no foreign writers.
The owner comes from STO's final validation context. Its count is sampled with
the total count under the same catalog registry lock. Execution revalidation
has no owner context and grants no exemption. Ordinary native leaf predicates
remain required independently. Existing locks in another catalog do not stale
an alias scan; an unpublished foreign writer in the scanned catalog does.

All ordinary mutation entry points reject overlap with an adopted alias before
effects, including replay and tombstones. Frame and table identity prevent a
handle from authorizing another transaction. The wrapper retains aliases across
participant suspension and releases its bindings on completion. Retained
caller handles continue to hold their pins until dropped. Abandoning an
installed participant preserves the native publication and fences its worker.

## Tentative writer admission

Both native engines now expose `stage_catalog_writer`,
`confirm_catalog_writer` and `cancel_catalog_writer`. Staging takes a nonzero
attempt number and returns `Pending`, `AlreadyWritable`, `SnapshotChanged` or
`WriterBusy`. A pending alias reserves its scope against other writer aliases
and ordinary writes in the same frame. It continues to read its captured base
and permits no private writes. Existing native row locks still control conflicts
with other transactions; this reservation does not lock the catalog globally.

`sto_core::catalog::adoption::State` owns the bounded local state transition.
Attempt numbers range from one through `u64::MAX >> 2`; they never wrap or reuse
a refused/canceled round. Repeating a pending stage or completed confirmation
is idempotent. Confirmation and cancellation require the exact attempt number.
Cancellation of a pending round is idempotent and preserves all observations.
An older cancellation cannot change a later round or a confirmed writer.
`AlreadyWritable` identifies a prior admission that the new call cannot undo.

Each staged alias enrolls a completion predicate in the original STO frame.
Final validation refuses unresolved admission even if the alias read no rows.
Execution checks continue to permit immutable reads while pending. Read-only
sealing/release also refuses a pending upgrade. Confirmation enables the
original row and range checks. A concurrent publication is still detected by
those original dependencies at prepare; confirmation does not replace them.
After any owner confirms, a failure requires original-transaction cleanup.

RocksDB waits until confirmation to request its physical scanner reservation.
Canceling a previously scanned alias therefore adds neither a scanner lock nor
a global range predicate. Masstree keeps tentative metadata in its original
catalog resource and preserves canonical native Row intents. Its wrapper
checks malformed attempt numbers before entering the retained frame, then
the native operation checks frame identity and attempt state again. This keeps
a stale control request from dooming an otherwise healthy participant while
preserving STO's existing failure behavior.

This is local admission machinery. The distributed caller must bind requests
to the original transaction, alias and attempt, collect and certify every owner,
cancel every pending owner on a typed refusal, and withhold writes until all
confirmations succeed. Lost replies or cancellation failures require fencing
and resolution of the original transaction. These RPC behaviors remain to be
implemented and qualified.

## Qualification

The isolated RocksDB gate passes 81 native cases in fresh processes, including
21 new alias histories. Strict Clippy passes with default features and with
`test-hooks`. The record at
`/build/logs/sql-catalog-transactions-rocks-qualified-01.json` binds the results
to 196 source inputs, the RocksDB archive, test binaries and logs. The small
development fixture compile failure is retained separately.

The new histories cover stale refusal followed by a successful newer alias,
independent overlays, read-only completion after publication, disjoint point
writers, several writable catalog scans in one frame, native lock contention,
positive and negative dependencies, phantoms, rollback, retained ordinary KV
dependencies, bounded access, reopening, checkpoint replacement and abandoned
submitted work.

These RocksDB results do not qualify SQLite ATTACH or distributed writer
adoption. The SQLite reference histories remain the expected frontend behavior.

The next storage contract records an optional native `OwnerId` in the existing
catalog writer reservation. `Pin::facts_for_owner` samples total publication
facts and the owner's reservation count under one registry lock. It includes
locks that predate capture and retains them through installation and physical
cleanup. Untagged writers remain foreign to every owner. Publication generations
still include every effective write. Ordinary view certification and writer
adoption continue to require the original zero-writer facts.

Masstree guards and borrowed lock tickets now register their actual native
owner. The wrapper accepts the same unencoded owner ID as native row locking and
checks the global fence around the sample. Masstree alias scan predicates
obtain the owner from STO's validation context. These facts do not grant lock
authority or replace native point and absence checks.

`/build/logs/sql-catalog-owner-qualified-01.json` binds this candidate's 196
inputs and both native archives to 148 default and 177 protocol-enabled core
tests, 81 RocksDB, 66 Masstree and 37 wrapper cases. All strict Clippy checks
pass. Four new core tests and three native tests cover scoped ownership,
preexisting locks, untagged writers, cancellation, physical installation,
cleanup, borrowed tickets, checked owner tags and unknown outcomes. The initial
development core filter selected zero tests and is not counted; both complete
core suites execute the new cases.

The Masstree alias gate passes 69 native and 61 wrapper cases in fresh processes,
strict Clippy for both packages, and four ownership compile-fail doctests.
`/build/logs/sql-catalog-transactions-masstree-qualified-01.json` binds the
results to 200 source inputs, the native archive and test binaries. There are
27 new histories: three low-level cases and 24 wrapper cases. They cover local
and heterogeneous commit, retained participants, old/fresh aliases, stale
refusal, own and foreign locks, phantom and ABA conflicts, late first reads,
private scans, canonical redo/replay, rollback, unknown outcomes, bounded
arguments, cross-frame handles and pin capacity.

The full-capacity development test found that completed protocol state retained
aliases until the next transaction began. Completion now clears that state,
and the unchanged capacity test passes without beginning another transaction.
Initial compile and Clippy failures are preserved in the development logs.
These results establish native alias operations only. Storage writer adapters,
distributed admission, shared-KV routing and Turso ATTACH remain the next work.

Existing callers also pass on these sources: ten Masstree storage cases and
16 runtime catalog-view histories, with strict storage-adapter Clippy.
`/build/logs/sql-catalog-masstree-runtime-qualified-01.json` binds 330 source
inputs and those binaries. The driver initially expected only the five storage
library cases; the full package also ran its five integration cases. Its count
was corrected to ten and the unchanged passing result retained before runtime
qualification continued. These histories exercise existing runtime reads;
they do not exercise the future distributed writer-adoption protocol.

The tentative-admission checkpoint passes 152 default and 181 protocol core
tests, 88 RocksDB cases, 70 Masstree cases and 68 wrapper cases. Strict Clippy
passes for the default native/core packages, protocol core and RocksDB test
hooks, with four ownership doctests.
`/build/logs/sql-catalog-adoption-qualified-01.json` binds 201 source inputs,
native archives, logs and test binaries. Its 19 new tests cover exact round
identity, partial-refusal cancellation, no writes/completion while pending,
confirmation races with publication, independent private effects and original
read dependencies. RocksDB's ordinary `insert` now rejects alias overlap before
checking existence, so a refused existing-key insert does not poison the frame.

Development failures are retained. The RocksDB read-only fixture initially
requested a write command and now uses `complete_read_only`. The Masstree stale
attempt case initially doomed its retained frame; the wrapper preflight fixes
that behavior and the unchanged retry history passes. No core error-handling or
native conflict check was weakened.

The shared storage API now exposes bound catalog aliases, point and range
access, native mutation, and exact stage/confirm/cancel operations. Alias
handles contain metadata; every operation checks the original native frame.
The model backend explicitly rejects these operations. Both native adapters
share nine conformance histories. RocksDB adds a tenth history for configured
table IDs and reopening committed alias writes.

RocksDB dispatches all alias operations through the participant's existing owner
lane. It preserves the original journal table mapping and incorporates point
and full-range timestamps into the existing commit dependency. Masstree forwards
to its retained native participant. Neither adapter creates another write set.
The histories cover private scans, tombstone dependencies, duplicate aliases,
stale/fresh writer attempts, rollback, legacy KV conflicts, invalid and foreign
handles, bounded arguments, exact cancellation and release of all snapshot pins.

The complete storage suites pass 17 RocksDB and 19 Masstree cases, with 19 new
histories. All 88 native RocksDB tests pass, along with the shared model contract,
strict Clippy for the three storage packages and both native RocksDB feature
profiles, and the storage ownership doctest. The only native change from the
tentative-admission checkpoint exposes two existing checks so the wrapper can
reject pending read-view sealing and overlapping legacy mutations before
changing its phase or observing a no-op mutation. Both engines pass all
183 runtime regression cases, including the existing 16 catalog-view histories.
`/build/logs/sql-catalog-storage-qualified-01.json` binds 338 source inputs,
native archives, logs and test binaries. These adapter results do not qualify
distributed alias writers or Turso ATTACH. The prior full SQL gate remains bound
to its recorded source revision.

Runtime confirmation now binds each certified capture to the original native
participant. Point reads and scan pages resume that participant, preserving
alias observations and full-range HLC dependencies. Canceled capture rounds
never bind native aliases. Repeated confirmation retains the same binding and
immutable base. Existing epoch, route, reader-claim and read-only completion
checks remain in force while distributed writer admission is implemented.

`/build/logs/sql-catalog-binding-qualified-01.json` binds 339 source inputs to
18 runtime alias histories on each engine and strict runtime Clippy. Two new
histories exhaust more cancellation/confirmation rounds than the native alias
limit and check independent bases and complete pin release. The existing
16 histories retain mixed-cut refusal, paging, capacity, logical table mapping
and lost-response cleanup coverage. The development runner initially received
a module prefix as an exact case name and selected no cases; that failed run
is not counted. Qualification names all 18 exact cases. The broader 183-case
runtime results remain bound to the preceding shared-storage checkpoint.

Distributed writer admission stages every owner before checking any owner's
catalog facts, then confirms every pending owner. Each operation carries the
exact alias and admission attempt. Typed stale, contention and capacity refusals
cancel every newly pending owner, including after an earlier cancellation
fails. Cancellation restores prior writer modes and leaves earlier aliases'
private effects intact. Lost or mismatched replies fence the original
transaction and require resolution of that identity. Confirmation cannot
return a recoverable refusal after the first owner confirms.

Alias mutations use the original participant, native private rows and canonical
journal table IDs. The runtime retains the original immutable authority before
effects, so later alias capture and scope extension can preserve earlier writes.
An old alias can remain readable while a fresh alias of the same catalog commits.
Only the admitted alias sees its private effects. Pending admission blocks
mutation, completion and competing legacy claim controls. A delayed successful
reply cannot revive an expired transaction or release a replacement writer's
claim.

The distributed writer gate passes 183 protocol tests, 215 runtime histories
per engine and 100 shared-KV histories per engine. The runtime inventories each
include all 48 catalog-view histories, with 30 new writer histories. Two new
wire tests check bounded requests and exact round identities. Strict protocol,
runtime and KV Clippy also pass. The 380-input record is
`/build/logs/sql-alias-writers-qualified-01.json` and includes the native archive,
test binary and log hashes. The prior full SQL composition gate remains bound
to `224e2e862`.

The new histories cover staged admission on all owners before validation,
publication between stages and after checks, partial claim promotion refusal,
lost replies at every control phase, delayed final confirmation after lease
expiry, original mutation fencing, lost prepare/commit resolution, canonical
redo and reopening configured table IDs. The first Masstree development fixture
opened a second worker on an already attached thread. Moving its verification
to a scoped thread fixed the fixture; no native ownership rule changed.
Shared-KV alias sessions, retained exports, sibling-reader exclusion and Turso
ATTACH still require their own integration work and qualification.

The core reader registry now distinguishes aliases of the same original
transaction. Exact retries retain one reader identity. An alias writer exempts
its own alias and original capture authority, while a sibling alias keeps its
gate pending. Pending and granted gates block new sibling captures. Completed
source exemptions name one exact reader, so they cannot exempt the source's
other aliases. Durable exclusion still waits for physical completion; recovery
drains old alias borrowers before reopening admission.

This core-only checkpoint passes 31 reader-exclusion histories, including eight
new cases, 183 protocol library tests and strict protocol Clippy. The complete
protocol decision proof verifies 92 obligations. Two new registered semantic
controls reject sibling exemption and fresh capture through a sibling's gate.
`/build/logs/sql-alias-readers-core-qualified-01.json` binds these sources and
results. Runtime capture and exclusion do not yet call the alias registry API.
The full upper adapter source audit still needs its mappings updated after
earlier catalog module splits. The isolated proof result does not replace that
audit or qualify SQL DELETE-mode sibling blocking.
Shared KV sessions now carry alias handles bound to the original transaction,
monotone capture serial and exact catalog scope. The runtime checks these
identities before dispatch. One staged map distinguishes alias targets while
retaining one global byte budget, generation and savepoint undo stack. Capture
and writer admission survive ROLLBACK TO; private row effects follow global
undo. Typed writer refusal preserves earlier catalogs' writes.

Retained completion reserves every alias's immutable base before flushing any
private row. All exports activate only after known physical completion of the
original transaction. Abort removes private overlays; an uncertain outcome
invalidates every export permanently. Only the writable alias receives its own
catalog publication allowance. Sibling aliases retain their original bases and
receive no allowance for another alias's writes. Alias cursors preserve their
position across confirmed completion.

The full shared-session gate passes 184 protocol tests, 57 staging models,
219 runtime histories and 120 KV histories per engine, plus strict core/runtime/KV
Clippy. Its runtime suites include four new immutable-export histories; its KV
suites include 20 new alias histories. The 387-input record is
`/build/logs/sql-alias-sessions-qualified-01.json`, including source, native archive,
binary and log hashes. Mainline fetch25 finds `8fbd65013` already included.
Alias-aware reader exclusion and joint retained successors remain incomplete.
These results do not qualify Turso ATTACH; the full SQL composition gate remains
bound to `224e2e862`.

Runtime capture now acquires a distinct reader guard for each alias before
creating its physical catalog view. Exact retries borrow that guard; cancellation
releases only the unconfirmed alias. Confirmed aliases and immutable exports
share the guard until their final borrower releases it. The Claims mutex protects
registry admission and weak-guard lookup, while temporary Arc owners outlive the
mutex guard so final cleanup cannot reenter the locked registry.

Reader exclusion now identifies the exact Reserved writer alias on every owner.
It exempts that alias and the original capture authority, while same-transaction
siblings keep the gate pending. Pending and granted gates reject fresh sibling
captures. A completed source exemption names one exact reader; its sibling
exports remain blockers. Partial gates and private effects survive typed refusal.
A lost or mismatched response fences the original attempt. Durable writer records
retain per-catalog exclusion flags until confirmed physical completion.

Shared KV sessions check alias identity and Reserved admission before dispatching
exclusion. Staged sessions promote that alias and retain pending gates through
global savepoint undo. The full 412-input gate passes 185 protocol tests,
31 reader-registry tests, 57 staging models, 230 runtime histories and 126 KV
histories per engine, plus strict core/runtime/KV Clippy. The runtime suites
include 63 catalog histories, including nine alias reader/exclusion cases and
two durable exclusion cases after lost prepare and commit replies. The KV suites
include 26 alias histories. Source, archive, binary and log hashes are recorded
in `/build/logs/sql-alias-reader-integration-qualified-01.json`.

The tracked upper audit now maps all 60 moved call sites and checks 771 sites
across 75 adapter files. Its complete 118-stage gate passes in 211.673 seconds,
including the alias proof controls. The report is
`/build/mako-upper/upper/runs/20261201T212611-bc_7s_g6/report.json`; its audit identity
is recorded in `/build/logs/sql-alias-upper-qualified-01.json`. Fetch26 finds
mainline `8fbd65013` already included. Joint retained alias successors, alias-aware
connection exclusion and Turso ATTACH integration remain required.

Eight additional SQLite 3.50.4 reference histories cover duplicate-alias
connection membership and explicit BEGIN. DELETE-to-WAL succeeds with an idle
duplicate; its journal cache still reports DELETE until its next real read.
WAL-to-DELETE returns SQLITE_BUSY while that duplicate or a foreign peer retains
membership, then succeeds after the last member detaches or reopens. Duplicate
aliases also make BEGIN IMMEDIATE and BEGIN EXCLUSIVE return SQLITE_BUSY in both
journal modes without leaving autocommit. Detaching the duplicate allows the same
BEGIN, write and COMMIT to succeed. The pinned reference and exact result checks
are `/build/sql-alias-connection-modes-probe-01/{reference,validated}.json`.
These eight cases supplement the earlier 24; they are not Mako qualifications.

Alias connection membership now has a separate claim for each confirmed alias.
The claim retains no data snapshot or epoch pin. Export retries keep the exact
lease; original physical completion activates it, while an uncertain completion
permanently invalidates its client owner. Heartbeats renew pending exports and
idle maintenance renews completed members. A completed binding checks the exact
provider, catalog scope and original owner set before writer admission. Another
catalog may already have private effects in the same transaction.

Connection exclusion first obtains granted data-reader gates on every owner,
then excludes idle members for that same writer alias. Its own member and one
exact completed source remain exempt. Duplicate aliases and the last borrowed
server reference keep exclusion pending. Global savepoint undo retains both
sets of gates. Durable records save both exclusion flags per catalog; lost
prepare or commit replies retain the original resolution identity and redo.

The full 417-input gate passes 186 protocol tests, 31 reader-registry cases,
57 staging models, 242 runtime histories and 131 KV histories per engine, plus
strict core/runtime/KV Clippy. The new cases include 12 runtime histories per
engine, with six lost or mismatched control replies and two durable completion
histories, plus five KV histories per engine. The record is
`/build/logs/sql-alias-connections-integration-qualified-01.json`. The first final
runtime Clippy check reused stale protocol metadata. Refreshing core source
timestamps rebuilt that metadata; all strict checks passed with the same 417
source hashes. The original failure log remains available.

The source audit preserves its previous 771 checks and adds 67, covering 838
sites in 78 files. All 118 upper stages pass in 211.227 seconds. The report is
`/build/mako-upper/upper/runs/20261201T214657-juavu7we/report.json`; its source identity
is recorded in `/build/logs/sql-alias-connections-upper-qualified-01.json`.
Joint retained aliases and Turso ATTACH remain required.

Joint retained successors now open one original transaction, import every old
alias under a distinct new handle and admit only the selected writer. A read-only
sibling keeps its old base and committed overlay even after a foreign publication.
Its later write admission requires equivalence with the current catalog. Typed
refusal preserves the other catalogs' private writes and the old retained reader.
Only current private changes enter redo; inherited committed values never flush
again. Global savepoints keep the inherited inputs while undoing new effects.

Inherited read exports reuse their existing physical reader. A local completion
marker binds the new handle to its exporting attempt, becoming usable only after
the original coordinator returns a known terminal result and its owner joins.
Unknown completion or abandonment fails that new marker permanently without
invalidating the earlier completed source. This marker is a trusted provider
handoff, not a new distributed completion decision. Native leases and the original
coordinator remain authoritative. Exporting before and after write admission
preserves each handle's immutable base.

Alias-only retention exports the actual aliases and uses one as the factory for
the next attempt. It does not export the unused initial capture as an extra
reader. Actual legacy reads or cursors still retain that initial base. The native
provider checks source runtime, exact catalog scope, completed outcome and the
original owner set before binding; read-only access also checks the new attempt
has not failed. Source publication checks and native alias admission jointly
refuse capture/admission races.

The full 420-input gate passes 186 protocol tests, 31 reader-registry cases,
57 staging models, 242 runtime histories and 144 KV histories per engine, plus
strict core/runtime/KV Clippy. Its 13 new KV histories per engine cover three
successive attempts, stale siblings, committed overlays and tombstones, global
undo, exact reader exemptions, two publication races, pending exports, lost
completion, abandonment, invalid sources and mixed legacy readers. Source,
archive, binary and log hashes are recorded in
`/build/logs/sql-alias-successors-integration-qualified-01.json`.

The source audit retains all 838 previous checks and adds 72, covering 910 sites
in 80 files. All 118 upper stages pass in 220.217 seconds. The report is
`/build/mako-upper/upper/runs/20261201T222043-d03252_l/report.json`; its identity is
recorded in `/build/logs/sql-alias-successors-upper-qualified-01.json`. Two audit
mappings were corrected after rustfmt inserted trailing commas; all 419 native
inputs remain identical to the combined gate. The first audit failure is retained.
SQL ATTACH routing still requires all 32 pinned SQLite histories and the failure
controls. Full SQL composition is a separate gate.

A retained alias reader can now open a shared continuation without admitting a
writer. It imports every earlier alias, then allows scope extension and capture
of a fresh attached catalog. The added history commits main=20, publishes a
foreign main=30 and aux=40, then reads old main=20 alongside fresh aux=40. It
writes aux=41, refuses the stale main writer without losing that write, and keeps
both old values through retained completion. The 14 successor histories pass on
both engines, together with 57 staging models and strict KV Clippy. Six audit
checks cover the read-only continuation and exact authorized-scope accessor;
all previous 910 checks remain. SQL ATTACH is still in development.

The first SQL attachment frontend checkpoint is patch
`0049-route-logical-attachments.patch`. Configured `ATTACH` and `DETACH` now
publish the provider's catalog handles into Turso. Data cursors, tree mutations,
metadata, journal settings and integrity checks select that handle. Its local
memory pager rejects native storage operations and is excluded from pager
completion. Commit and savepoints remain owned by the main logical session.

Logical schema snapshots retain each attachment's identity as well as its schema.
An attachment created after a savepoint survives rollback; its schema changes
are undone. Reusing a detached frontend database ID cannot restore the old
attachment's schema. Schema rollback invalidates cursors only in catalogs with
schema changes. Eleven SQL histories pass on each engine, and all 168 existing
logical models pass. The combined provider/frontend gate passes 32 histories on each engine
and strict SQL Clippy. Its 693 frozen sources, patched tree, logs and binaries
are recorded in `/build/logs/sql-attachment-frontend-qualified-01.json`.

Patch `0050-refresh-logical-preparation-schema.patch` adds the missing lookup
refresh. A translation lookup failure retries once after the provider reads each
catalog's exact captured schema or completes an independent certified probe.
It preserves private effects, savepoints, idle connection membership and lazy
capture. Unknown probe completion fences the connection under the probe's
original identity without committing the parent's writes. The seven new
histories cover newly created tables, columns and indexes, duplicate aliases,
older savepoints, private DDL, detached handles and lost completion.

The combined provider/frontend gate now passes 39 focused histories on each
engine, all 168 logical models and strict SQL Clippy. Its 695 frozen sources,
patched tree `2b5f7aecc9b61acc6b10ff45c2ed555b81d4e7fd`, logs and binaries are
recorded in `/build/logs/sql-schema-lookup-qualified-01.json`. The reference at
`/build/sql-attach-prepare-schema-01/reference.json` confirms that a peer update
between prepare and step remains visible without changing the parent's write.

Patch `0051-preserve-unread-main-with-attachments.patch` closes three failures
from the 32-history attachment matrix. DETACH of a used catalog returns
SQLITE_ERROR. Work confined to logical attachments does not capture main merely
to coordinate the shared transaction. A later first read of main therefore sees
a peer's committed update in both DELETE and WAL policies. Native TEMP/private
pager coordination still uses the existing path and needs separate qualification.

The matrix stores typed rows, primary result codes and all three connections'
autocommit states for 484 steps. The checked-in C oracle and Python verifier
replay the same histories with pinned SQLite 3.50.4. All 32 histories pass on both
Mako engines. Two parameterized cases cover 20 additional unread-main variants
across queries, pragmas and schema changes. The combined gate passes 73 focused
histories per engine, 168 models and strict SQL Clippy, using 940 frozen inputs
and prepared frontend tree `5120616e467c3d6adac550c02d82b46e65dbc339`.
`/build/logs/sql-attachment-matrix-qualified-01.json` records hashes and preserves
the first three failures. The reference replay is in
`/build/sql-attachment-matrix-reference-02/validated.json`.

Current mainline is merged in `f3941a723`. Its attachment/KV composition passes
145 native histories per engine, 57 staging models and strict KV Clippy against
660 frozen inputs. All 171 upper stages pass in 248.61 seconds, within the
original 300-second limit. Records are
`/build/logs/sql-attachment-mainline-kv-qualified-01.json` and
`/build/logs/sql-attachment-mainline-upper-qualified-01.json`.

Patch `0052-check-logical-connection-before-sql.patch` adds a provider health
check before preparation and each statement step. Mako checks the existing
failure fence and connection leases under its state lock. It neither opens a
transaction nor captures a catalog, changes marks or submits completion.
The existing cleanup path remains responsible for reset and drop.

Five new histories cover constant/private preparation, previously prepared
statements, a retained TEMP cursor before and after external resolution, and
lazy catalog capture with savepoints under both journal policies. The baseline
allowed `SELECT 1` preparation after an uncertain commit. The combined gate
passes 90 focused native histories per engine, 168 models and strict SQL Clippy
against 942 frozen inputs. Prepared tree
`957b4b36f1d0402d1066abb1cd9431e337c30874` and the original failure are recorded in
`/build/logs/sql-connection-health-qualified-01.json`.

Patch `0053-private-logical-attachments.patch` adds exact `:memory:` and
empty-name private attachments. Other names still require configured Mako
catalogs. Private pagers keep local rows, indexes and schema, inherit immutable
readonly permission, and participate in savepoint and completion handling.
Private-only SQL and TEMP-only SQL leave an unread main catalog lazy.

Unqualified journal setters visit attached catalogs before main. At this
checkpoint Mako completed each implicit transition independently. The
[later C probes](journal-busy.md#attached-catalogs) found that SQLite
keeps the earlier reported mode but can roll back its stored header. A lost intermediate commit
reply retains its original transaction identity and stops before changing main.
Memory attachments accept MEMORY/OFF; empty-name private catalogs retain their
rollback-mode settings. Active modifications prevent private mode changes.

Twenty-five checked-in reference histories compare 326 SQL steps with pinned
SQLite 3.50.4. Four further native histories exercise exact names and isolation,
private DDL during persistent schema probes, reused attachment slots and unknown
completion. All 119 focused histories pass on each engine, with strict SQL
Clippy and 170 logical models. Two new models pause or fail between two private
pager completions after a known main commit. Reset, drop and interrupt preserve
that single committed main outcome; a private completion failure fences all SQL.

The 946 frozen input hashes, prepared tree
`67eb75326db8807d8c9298e862f71578bc680248`, binary hashes and preserved development
failures are in `/build/logs/sql-private-attachments-qualified-01.json`.
The pinned reference records are
`/build/sql-private-attachment-reference-validated-01/validated.json` and
`/build/sql-attachment-journal-reference-validated-01/validated.json`.
The development failures include obsolete memory-attachment rejection tests,
a failure-hook identity collision and a fault injected into an earlier schema
probe. The final model run restores the original hook identity and injects
between actual private pager completions; the corrected native fault targets
the journal statement after preparation.

Patch `0054-check-logical-health-before-compilation.patch` closes the direct
compilation entry point gap. Query and consume returned statements after an
unknown commit, and failed execute/batch PRAGMAs changed `query_only` and
`defer_foreign_keys` during translation. Three native controls reproduce those
failures. The private completion model also reproduces an unfenced query after
a known main commit followed by a private pager failure.

The common compiler now checks connection health before schema work and
translation. It preserves the original uncertain identity after resolution,
keeps settings unchanged on refusal and leaves cleanup on its established path.
All 18 focused histories per engine, 170 models and strict SQL Clippy pass
against 947 frozen inputs at prepared tree
`ef9024d404ae3629789825db7b202f0585f64427`. The record is
`/build/logs/sql-compile-health-qualified-01.json`; qualified native binaries are
retained in `/build/artifacts/sql-compile-health-01`. This extends the preceding
119-history checkpoint; it does not claim a repeat of the full combined gate.
Full compatibility still requires combined SQL gates, broader corpus,
application APIs and distributed recovery.

Patch `0055-private-pager-controls-and-cdc-admission.patch` selects the actual
catalog before rejecting physical page operations. Private attachments use their
pager for page counts, enforced page limits and integrity checks. Checkpoint
queries report that these private databases have no public WAL and reject an
active transaction on that database. Two SQLite reference histories cover 50
steps, including a full-database error and index-page reuse after DROP.

Change capture now declares its main-database write even when the changed table
is attached. Native histories cover savepoint undo, whole-transaction rollback,
refused main admission and an unknown commit without replaying change records.
The pending-begin model exposed cleanup ownership being recorded after a yield;
the frontend now records it before starting that operation. The model's rollback
also clears its abandoned pending-begin marker. The final checkpoint passes 127
focused native histories on each Mako engine, 172 logical models and strict SQL
Clippy against 950 frozen inputs. Both 25-step SQLite private-page histories pass.
The prepared tree is `a57e13378e9c0835f97eaad18b7dbcb58c89bd4b`; evidence is in
`/build/logs/sql-private-pager-qualified-03.json`, with native executables
in `/build/artifacts/sql-private-pager-01`.

The original development run failed while opening the temporary-page fixture,
before executing its SQL steps. Its log remains in
`/build/logs/sql-private-pager-native-development-01.log`. Both final engine
runs execute that fixture successfully; no separate initialization fix is
claimed. A later production-feature compile check found the test module's missing
`test-hooks` guard and another missing guard on a page-size fault-injection test.
Adding these guards leaves all qualified test bodies unchanged. Both production feature sets compile and both test-hook feature sets
pass strict Clippy; record 03 explicitly inherits the native runs from record 01.
Earlier page-control/CDC failures and pending-begin model failures
remain linked from the qualification record. Logical main page counts and
limits remain unsupported at this checkpoint; full composition is still required.

Run these component gates inside the development container:

```sh
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package sto-rocksdb --features test-hooks --timeout 600
cargo clippy --locked --manifest-path crates/Cargo.toml -p sto-rocksdb \
  --all-targets --no-deps -- -D warnings
cargo clippy --locked --manifest-path crates/Cargo.toml -p sto-rocksdb \
  --features test-hooks --all-targets --no-deps -- -D warnings
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package sto-masstree --timeout 600
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package sto-masstree-api --timeout 600
cargo clippy --locked --manifest-path crates/Cargo.toml \
  -p sto-masstree -p sto-masstree-api --all-targets --no-deps -- -D warnings
cargo test --locked --manifest-path crates/Cargo.toml \
  -p sto-masstree -p sto-masstree-api --doc
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-storage-rocksdb --timeout 600
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-storage-masstree --timeout 600
cargo clippy --locked --manifest-path crates/Cargo.toml \
  -p mako-storage-api -p mako-storage-rocksdb -p mako-storage-masstree \
  --all-targets --no-deps -- -D warnings
```

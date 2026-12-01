# TEMP transactions and stored schema text

This checkpoint is in progress. The feature worktree contains the qualified
TEMP and CREATE-text frontend patches plus new Mako histories. Combined Mako
qualification found a TEMP-trigger/RETURNING mismatch. Its expectation remains
unchanged. The qualified frontend fix is integrated, and that same Mako
history now passes on RocksDB.

Turso keeps TEMP tables, indexes, views and triggers in a connection's private
execution store. Mako still owns every persistent main-table and catalog
transaction. TEMP statements use private statement journals and savepoints;
read-only main connections can write TEMP unless `query_only` forbids writes.
After Mako admits a commit, frontend reset, drop and interruption finish that
same operation. A later TEMP completion failure reports the known main commit
and fences the connection rather than replaying SQL.

The three TEMP frontend checkpoints pass independently. The latest passes
146 logical-storage tests, 1,874 core tests with nine existing ignored tests,
and 23,848 native SQL cases with 873 recorded skips. It covers TEMP metadata,
checkpoint cursor ownership, `temp_store` value parsing, same-value assignments
and refusal to replace TEMP while its cursors remain active. These results do
not establish Mako integration or complete TEMP compatibility.

The stored-schema-text fix passes its frontend qualification. SQLite preserves
ordinary CREATE text after normalizing the prefix. It also uses different
end positions for tables, indexes, views and triggers. Twenty-eight exact
SQLite-controlled cases cover those distinctions, quoting, comments, UTF-8 and
statement boundaries. They pass, along with 147 logical-storage tests, 36
dialect tests, 1,874 core tests, 23,876 native SQL cases and 644 shared SQL cases
through the PostgreSQL frontend. The native run retains 873 recorded skips.
Removing TEMP from stored trigger text also required taking trigger ownership
from its catalog database when reloading the schema. Six existing logical
tests exposed that interaction before the ownership fix.

Four native expectations assumed canonical CREATE spacing. The ordinary
attached-index case now matches the pinned SQLite oracle. Three Turso-only
NULL-ordering cases now compare their original text while retaining every
clause assertion. The first full run's four failures remain recorded. The
final tree also removes two trailing spaces from a fixture line; a fresh
SQLite capture and all 28 focused cases confirm unchanged expected bytes.
Production and model inputs match the full regression run.

The frontend commit is `70f78166c`; its tree is
`bae5d3ade28e07ea783e49dc917acaec327b7464`. Source records, failure logs and
qualification records are under `/var/tmp/mako-turso-sql-build/logs`, with the
`sql-schema-text` prefix. The next Mako selection contains 2,497 expected cases,
including 161 restored or added TEMP and schema-text cases.

The current gate runs the unchanged
failing comparison, new TEMP histories, and both engines' full adapter and
selected SQL suites. New histories cover connection privacy, schema rollback,
active cursors, metadata, engine restart and uncertain commit resolution after
replica failover. Frontend passes must not be reported as backend passes.

The first Mako rerun exposed recursion in its dialect wrapper: the default
formatter called the wrapper's internal dialect, which is the wrapper itself.
Mako now delegates CREATE formatting explicitly to `SqliteDialect`, as it does
parsing. The original failure log and source inputs remain recorded, and the
same comparison now passes on RocksDB with that adapter fix. The full adapter
and selected-corpus runs on both engines remain in progress.

RocksDB has since passed all 162 native, six replication and seven distributed
histories in the combined gate. Its remaining adapter stages and both engines' complete
selected-corpus checks must still finish before this checkpoint is qualified.
The subsequent differential stage fails when a TEMP AFTER trigger raises
IGNORE for row 2: SQLite returns rows 1 and 3, while Turso also returns row 2.
The remaining 21 differential histories pass in a separate discovery run,
bringing the observed result to 35 passes and one failure. The full gate
stopped. RocksDB corpus discovery completed against its unchanged inputs with
2,496 passes, one failure and one declared skip. Reading `PRAGMA main.page_size`
fails with "logical transaction has not begun" after the TEMP page-size control.
That case remains unchanged and required. The discovery record is
`logs/sql-temp-schema-corpus-discovery-result-01.json`.

The frontend reproducer covers INSERT, UPDATE, DELETE and UPSERT with triggers
in main, TEMP, and both schemas. It passes 32 controls and fails 32 involving
TEMP triggers on main tables. Four added DELETE-cascade controls also fail
because RETURNING runs before the cascade. SQLite's instruction traces retain
the required order for the fix.

The trigger/RETURNING correction is qualified at commit `38508ae84`, tree
`57d589fed71bccecc48cc22d4abf9fadd4f283c7`. It passes 154 logical models,
1,874 core tests with nine ignores, 23,996 native SQL cases with 873 skips,
and 644 shared PostgreSQL cases. All 68 focused SQL cases and both focused
logical models pass. Twenty-two instruction comparisons check trigger order,
IGNORE destinations, cascades and WITHOUT ROWID paths. The original Mako
failure now passes after integration on RocksDB. SQLite can place RETURNING
among many TEMP triggers according to a pointer-dependent hash order; the
tests retain repeated oracle captures rather than asserting one portable order
for that case.

The separate TEMP journal frontend is qualified at commit `a5af3bc67`, tree
`8f2fcb394c273050bb998675ee3d8145f4bdbd09`. It passes 153 logical models,
1,874 core tests with nine existing ignores, 23,928 native SQL cases with 873
recorded skips, and 644 shared PostgreSQL cases. Fifty-two new SQL controls
cover FILE/MEMORY mode choices, prefixes, no-op and modified transactions,
savepoint undo, and `query_only`. Six new logical histories also cover failed
statements, spilled pages and prepared global setters.

Two added controls exposed bugs during this work. Savepoint rollback to an
empty TEMP schema cleared the dirty-page set, which incorrectly allowed a
journal change. A separate transaction-modified flag now survives that undo.
A TEMP header write also needs to expire older prepared statements, including
an unexecuted global setter prepared before TEMP existed. Both failing
comparisons now pass. One old native MVCC-ignore expectation changed from
`wal` to `delete` after an exact pinned-SQLite file-backed control confirmed
that value; its main-table row assertion remains intact.

This journal patch is committed in its isolated frontend checkout and archived
as `logs/sql-temp-journal-packaged-0039.patch` under the build directory. It is
now integrated with three Mako histories. The current root input record binds
241 source files, 165 native histories and 2,617 selected SQL cases. All three
new native histories and 120 focused SQL cases pass on RocksDB. The known
page-size failure still prevents combined qualification. ALTER text has 30 observed failing
SQLite comparisons covering ADD/DROP COLUMN, renames and dependent objects.
The isolated ADD/DROP work adds 22 comment, quoting and Unicode controls.
All 37 initial ADD/DROP cases failed before its implementation. The final
frontend passes 156 logical models, 1,874 core tests with nine ignores,
24,035 native SQL cases with 873 skips, and 644 shared PostgreSQL cases. Its
556 affected SQL cases also pass. Two additional boundary cases exposed parser
lookahead consuming comments after a semicolon; both pass after the fix.
Three older schema expectations now retain source spelling, with pinned SQLite
controls for the foreign keys and an equivalent quoted-collation case.

This ADD/DROP change is committed at `a71eb1d64`, tree
`cafc90ba7636a5131812c6ada1a9f765c5e5d6b4`, and integrated as patch 41 with an
explicit formatter delegate in Mako's dialect wrapper. The unchanged schema
differential and all 39 new SQL cases pass on RocksDB. Full adapter suites on
both engines are running against the 247 inputs frozen in
`logs/sql-temp-schema-inputs-04.json`. Their selected corpus now has 2,656 cases;
the known page-size failure remains required. Four instruction comparisons
confirm schema writes precede the DROP row rewrite. Renames remain a separate
required change.

Page-size work now has nine file-backed SQLite oracle histories covering
multiple connections, read-only access, reopen, first writes and savepoint undo.
They show that a getter uses the connection's cached size without starting a
data transaction. A peer refreshes that cache on real database access, and a
full rollback discards first-write materialization while retaining the local
choice until reopen. Three new logical model tests fail on the old frontend.
The dedicated logical metadata callback is qualified at commit `c49970a51`,
tree `91b26e1463d93ce193c0088ad2bc637891a73935`. Its five focused histories,
161 logical models, 1,874 core tests with nine ignores, 24,035 native SQL cases
with 873 skips, and 644 shared PostgreSQL cases pass. Cached getters also
respect failed completion, and TEMP creation uses the provider's current size.
The package is `logs/sql-logical-page-size-packaged-0042.patch`; it is not yet
in Mako's patch series.

An isolated copy of the storage crate passes 41 tests and strict Clippy with a
format-3 header that records the journal policy and optional page size. Earlier
headers cannot distinguish an empty database from missing geometry, so the new
decoder rejects them under the repository's development format policy. The
provider draft stages first materialization with the admitted writer and
restages it after SQL savepoint undo. Eight native histories, one replication
history and fixture import checks are prepared but have not run. The added
histories cover engine reopen, leader loss and resolution of the original
commit decision. The provider, storage and importer changes
are not yet integrated. Fixture import must preserve both nondefault sizes and
an unmaterialized empty source; assigning a zero-valued cookie would otherwise
materialize that source during setup.

The latest fetch and merge check found mainline `8fbd65013` already included.
`logs/sql-temp-schema-mainline-04.json` binds that check to all 247 unchanged
production inputs while the combined adapter gate runs.
The root41 RocksDB adapter gate now passes all 165 native, six replication,
seven distributed, 36 differential and 86 shared-KV histories, plus strict
Clippy. Its result is recorded in
`logs/sql-alter-column-rocksdb-adapter-result-01.json`. Masstree passes the
same complete gate on the same frozen inputs, recorded in
`logs/sql-alter-column-masstree-adapter-result-01.json`.
These passes do not qualify the selected corpus or the
unapplied page-size provider. The refreshed mainline fetch and merge still
report `8fbd65013` already included, recorded in
`logs/sql-temp-schema-mainline-05.json`.

An isolated rename candidate starts from qualified frontend42. Its initial
54-case comparison with pinned SQLite passed one refusal and failed 53 positive
controls. Parser identifiers now retain their source ranges, and semantic
rewrites mark the specific tokens to replace. SQLite's formatter preserves the
rest of the stored SQL. PostgreSQL retains canonical AST formatting. Cached
triggers reparse their stored SQL before using token positions.

Table-only integration passed 17 controls. Column integration raised that to
52, exposing TEMP-trigger ownership and mixed-case table-name gaps. Eight added
lifecycle controls initially passed five and exposed three-part table references,
TEMP shadows and case-sensitive catalog lookups. All 62 focused SQL controls
now pass. Native SQL discovery completed with 24,080 passes, 17 failures and
873 skips. Sixteen failures reflect older canonical-text expectations. Their
replacement outputs have pinned SQLite controls; the self-reference assertion
still requires a match and now includes SQLite's double quotes. The remaining
failure is SQLite's rejection of a TEMP-table column rename whose trigger uses
the new column name. Four additional oracle histories distinguish that case
from a TEMP trigger on a main table. The candidate now preserves the rejection.

Both new logical histories and all 163 logical models pass. They check rows,
indexes, trigger effects, original schema text after undo and reopening.
The first core run failed the existing planner-size guard. Identifier ranges
now use shared immutable metadata, and the unchanged guard passes. The candidate
also passes 15 rewrite helpers, 45 parser checks, three formatter checks and all
1,874 core tests with nine existing ignores.

Six namespace oracle histories produce nine SQL controls. They first exposed
six failures. Expression rewrites now compare resolved database identity;
SQLite's name-based INSERT/UPDATE destination-list behavior remains intact.
Four automatic-index histories exposed three case failures. Catalog names now
preserve the declared table case and follow subsequent table renames. All 13
new controls pass. The full frontend SQL suites and four instruction comparisons pass.
The qualified commit is `cbade4cff1b8048706233a4f052600b3bbc0edcd`, tree
`d16b23044b1e78a0207e37938b7c8ae0fdba1de6`. It passes 24,110 native SQL cases
with 873 existing skips and all 644 shared PostgreSQL cases. The remaining nine
multiline expectation failures were test-runner indentation loss; those checks
now compare exact SQLite bytes through `hex(sql)`. Records are
`sql-rename-preflight-qualified-01.json` and `sql-rename-commit-01.json`.
Broader catalog-object spelling and remaining binding cases are still
compatibility work beyond these controls.

Page-size integration exposed a cold connection cache bug. Turso's schema load
is lazy, so the provider must certify its initial format read at connection open.
Two new pinned SQLite histories retain the expected stale value through BEGIN
until real SQL access. All eight native histories then pass. The first-write
leader-loss history and existing idle-WAL fencing history pass as well. The
latter now distinguishes the completed opening metadata read from the later
schema probe that exports membership; all captured IDs remain checked.

Four fixture variants pass after reproducing the old importer's empty-source
materialization failure. The original 35-case TEMP selection passes unchanged,
including `pragma-temp-page-size-independent-of-main`. Root storage passes
41 tests and strict Clippy. The intermediate root42 identity and focused results
are in `sql-page-size-mako-inputs-01.json` and
`sql-page-size-mako-focused-result-01.json`.

Frontend43 is now applied to Mako with an explicit formatter delegate. Its
initial native control failed on root42; afterward both new native histories,
the new replica history, original schema differential and all 75 SQL controls
pass on Masstree. They cover rowid/WITHOUT ROWID index lookups, trigger effects,
savepoint undo, stale prepared queries, reopening, lost replies and leader loss.
The focused result is `sql-rename-mako-focused-result-01.json`.

The first combined run on 261 inputs stopped in the existing journal-transition
connection-opening test. The new page-size bootstrap read acquired a SQL reader
claim and returned Busy while the owner held exclusion. SQLite permits that
opening metadata observation. The original failure and inputs05 remain retained.

The shared KV boundary now provides a scoped, single-point metadata read. It
returns bytes only after ordinary OCC/2PC completion, without a SQL reader claim,
connection membership or reusable view. Ownership, prefix bounds, authority,
migration protection and uncertain-outcome identity still apply. The format
provider uses that operation only for opening header metadata. Three focused
native histories and three KV histories pass, including the original failure,
committed-versus-private page size and lost completion replies. The pinned SQLite
opening controls and checks are recorded in `sql-metadata-open-focused-01.json`.

The replacement root43 run on 265 inputs passed 177 native and eight replication
histories on RocksDB, then stopped when the restarted SQL child unwrapped an
uncertain opening-metadata result. The failure is retained in
`sql-metadata-open-combined-failure-02.json`. The child now reports that result
without exposing a connection. The parent resolves the original transaction
ID twice, confirms no replacement capture during resolution, and then opens a
fresh connection. This recovery history and a new lost-opening-reply history
pass on both engines in `sql-opening-recovery-focused-result-01.json`.
The remaining checks from that failed combined run did not execute.

Frontend44 is qualified at `7af0ea0ed09ac5c75d31bd71c9878e6f7a1df921`.
Cached `page_size` preparation and reprepare avoid catalog reads and SQL reader
admission while retaining provider fencing for getters, setters and EXPLAIN.
Its two new models failed on frontend43. The fix passes 165 logical models,
1,874 core tests, 24,110 native SQL cases and 644 PostgreSQL cases. Qualification
is recorded in `sql-page-opening-preflight-qualified-01.json`.

Frontend45 is qualified at `ecdd1c77022e530709a513676893dcc4162d62c8`.
It preserves declared object names in catalog rows and metadata pragmas.
The original 28 SQLite controls failed before the fix. Its logical history then
exposed automatic-index names retaining the old table spelling after rename;
the corrected cached schema passes that history and four additional SQLite
rename controls. It passes 166 models, 1,874 core tests, 24,142 native SQL cases,
644 PostgreSQL cases and four index mutation instruction comparisons. See
`sql-catalog-names-preflight-qualified-01.json`.

Frontend46 is qualified at `f2dcc5e567627e317ad8e3f81e9b97dedf101177`, tree
`a62d6fb15d63024a1fa59ea57d8db4edaf47fcf9`. TEMP creation uses the connection's
last requested page size, with 4096 as the absent or invalid-hint default.
A cold connection to an 8192-byte main database therefore starts TEMP at 4096.
Six of eight SQL controls and both logical reopen/reset models failed before
the fix. All now pass, together with 168 logical models, 1,874 core tests,
24,150 native SQL cases and 644 PostgreSQL cases. The existing nine core ignores
and 873 SQL skips remain. See `sql-temp-page-hint-preflight-qualified-01.json`.

All three patches are applied to Mako. New native catalog-name and cached-prepare
histories failed on frontend43. After integration, all 12 affected native cases
and both opening-recovery histories pass on both engines. The first focused corpus
run found an outdated fixture-import assertion: after requesting 16384, a new
TEMP database uses 16384 even when main keeps its stored size. The four pinned
SQLite histories in `sql-fixture-temp-page-hint-probe-01/reference.json` confirm
that correction. The original failure is retained in
`sql-catalog-page-fixture-failure-01.json`. The corrected importer tests and all
40 new SQL controls pass on both engines, with strict corpus-runner Clippy.
Results are recorded in `sql-catalog-page-mako-focused-result-01.json`.

`sql-temp-schema-inputs-08.json` freezes 271 source files. The combined gate
requires 179 native, eight replication, eight distributed, 36 differential,
89 KV and 2,771 selected SQL passes per engine, plus strict Clippy. Its 106
selected files retain the previous 2,731 cases unchanged and add 32 catalog-name
and eight TEMP page-size controls. The first RocksDB run passed 179 native,
eight replication, eight distributed and 36 differential histories. Its KV
gate then found a test unwrapping transient Busy at `queue.resolve()`, after
the later write had committed. This result is permitted by the queued API
while cleanup owns the stream. The failure is preserved in
`sql-catalog-page-queued-resolution-failure-01.json`.

`sql-temp-schema-inputs-09.json` freezes the sole test correction. It retries
only Busy within 30 seconds, checks the original ID on every retry, and retains
the Commit and later-write assertions. Production inputs are unchanged.
The focused resolution case passes on both engines, recorded in
`sql-catalog-page-queued-resolution-focused-01.json`. All 89 RocksDB KV cases pass. Strict Clippy then found three needless borrows
in two native test files. Inputs10 removes those borrows, with no SQL-text,
assertion or production changes. Strict Clippy and all three affected histories
pass on both engines. `sql-catalog-page-rocksdb-adapter-qualified-01.json`
records the RocksDB adapter result and its explicit test-only inheritance
across inputs08,09,10. The RocksDB selected corpus passes all 2,771 cases, with the existing
custom-types extension skip. `sql-catalog-page-rocksdb-qualified-01.json` binds
the adapter and corpus results. The complete Masstree adapter and selected
corpus are running. The two-engine candidate is not yet qualified. Component accounting totals 170,533 Source and
354,881 Total LOC, checked in `sql-temp-schema-inventory-09.log`.
Mainline `8fbd65013` remains included after fetch and merge, recorded in
`sql-temp-schema-mainline-13.json`.

The isolated ATTACH foundation adds a bounded, canonical collection of distinct
catalog scopes and one shared staging history. Protocol tests pass 139 cases;
KV unit and staged-session suites pass six and 47, plus strict Clippy. A negative
control caught a provider changing scopes during read-view capture; the fix
aborts before exposing data and preserves uncertain cleanup identity. The draft
and its source hashes are recorded in `sql-scope-set-foundation-qualified-01.json`.
It is not applied to the feature worktree. The next isolated journal draft
passes 193 protocol checks and strict Clippy, recorded in
`sql-multi-scope-journal-qualified-01.json`. Its prepare and checkpoint formats
retain every catalog's writer mode and exclusion flags, reject out-of-scope
redo and changed retries, and preserve existing encodings.

The runtime recovery draft now holds a collection of claims and releases each
only after confirmed physical completion. Four new histories cover commit and
abort with empty reservations or rows in two catalogs. The final tests use an
explicit recovery barrier and canonical redo ordering; populated prepared writes
retain the existing global certified-view exclusion. Reservation-only controls
separately check prefix isolation. All four histories and 137 runtime library
tests pass on RocksDB, plus strict Clippy. The source is bound by
`sql-catalog-recovery-rocksdb-qualified-01.json`. A test-only engine selector now
checks the actual backend before running these histories on both engines.
All four pass on RocksDB and Masstree. The final strict Clippy check also passes;
its source hashes and validation history are in
`sql-catalog-recovery-engines-qualified-01.json`. Isolated commit `90f3fddd3`
records the scope, journal and recovery changes.

The next isolated reader draft freezes 38 inputs in
`sql-catalog-reader-inputs-03.json`. The protocol gate passes 188 checks and
strict Clippy. Seven native histories pass on both engines, also with strict
Clippy. They cover one fixed base on every owner, exact exported catalog scopes,
reader and connection exemptions selected by catalog, refused partial capture,
finishing guard cleanup, and lost first/last-owner replies resolved under the
original transaction ID. All 144 RocksDB runtime regressions pass. Commit
`93ff7924c` records this isolated checkpoint, qualified in
`sql-catalog-readers-qualified-01.json` with source and binary hashes.
The earlier compile failure was a test helper returning `Schema` instead of its
`Arc`; strict Clippy then required a checked reader binding in connection export.
Both failure logs are retained. The candidate is not yet applied to the feature
worktree. The next writer draft now qualifies 12 native histories on each engine,
156 RocksDB runtime regressions and 209 protocol checks, with strict Clippy.
`sql-catalog-writers-qualified-01.json` binds 43 source files and both native
binaries. Requests can mix Shared and Reserved catalog modes. Later refusal
undoes only new acquisitions and provisional promotions; lost replies fence
the original transaction until resolution. Per-catalog reader and connection
exclusion flags survive prepare. The initial compile and fixture-nonce failures
are retained in its validation history. Isolated commit `6731b2a00` records this
writer checkpoint. The shared-KV bridge now passes six unit and 52 staged-model
cases, six native histories per engine, all 92 isolated RocksDB KV histories and
strict Clippy. `sql-catalog-kv-qualified-01.json` binds 53 source files and both
native binaries. Isolated commit `9b5efafa9` records the bridge, with component
accounting at 171,457 Source and 356,766 Total LOC in that checkout. Its full suite is the 86 previous histories plus six new cases;
root's three metadata histories are absent from the isolated base. Native cases
use ports 20000..21000, disjoint from root's 41000..64000 range.

Eight further pinned SQLite histories are saved in
`sql-catalog-snapshots-probe-01/reference.json`. They confirm independent catalog
snapshot timing, catalog-local writer upgrades after an unrelated publication,
and distinct read/overlay visibility for duplicate aliases of one file. Live
scope extension, those timing semantics and SQL ATTACH routing remain incomplete.
No global-snapshot substitution has been accepted as a compatibility waiver.

The isolated live-authorization draft adds exact expected/desired scope sets and
prepare/confirm/cancel messages. Older exported views and memberships retain
their original capabilities through extension and completion. It passes 181
protocol checks and strict Clippy. All 11 RocksDB histories pass. The initial
Masstree fixture tried to own two native workers on one thread; the correction
moves foreign publication to another thread and uses service actors for foreign
gates. `sql-catalog-extension-inputs-02.json` freezes 58 inputs, with unchanged
production relative to inputs01. Corrected tests now pass on both engines, and
all 167 runtime regressions and 92 isolated KV histories pass. Commit
`07d0c7ada` records this checkpoint. `sql-catalog-extension-qualified-01.json`
binds the 58 source inputs, protocol/runtime/KV logs and native binaries; the
component inventory is 171,874 Source and 357,843 Total LOC.
Earlier temporary-scope and OCC-expectation fixture failures are retained in
the input history. This adds authorization on existing physical views; later
per-database capture remains separate.

The shared-KV extension candidate is in `/build/mako-sql-extension-kv`, with
native binaries under `/build/sql-extension-native-target` and ports
21000..22000. Its six unit and 57 staged-model cases pass with strict Clippy.
It also compiles with both engine configurations. Five new native histories
cover staged effects/savepoints, exact old/new exports, refused additions,
unchanged ownership after invalid requests, and loss of the completion reply.
The first native Clippy run required `inspect_err` for export invalidation;
`sql-catalog-extension-kv-inputs-02.json` records that correction across 60
frozen inputs. All five histories pass on each engine, with strict Clippy,
recorded in `sql-catalog-extension-kv-focused-result-01.json`. All 97 KV
regressions now pass. `sql-catalog-extension-kv-qualified-01.json` records the
completed gate, and commit `389206d88` records the bridge. Its component inventory
is 171,963 Source and 358,305 Total LOC. The original
runtime candidate and root SQL inputs remain unchanged.

Remaining work includes the combined TEMP/schema gates, cached metadata preparation,
persistent multi-catalog ATTACH, main checkpoint behavior, the full applicable
corpus, application APIs, recovery, sanitizers and performance qualification.
No required SQLite behavior is waived by this checkpoint.


Mainline was fetched again at the native extension checkpoint. The no-op merge
is recorded in `sql-temp-schema-mainline-14.json`: origin/mako-dev remains
8fbd6501385c17e5cdbff9dd568dbb2bd5877a2a, and all 271 frozen root input hashes
still match. The next independent physical-view candidate is frozen in
`sql-independent-views-inputs-03.json`. Seven RocksDB view cases, four Masstree
view cases, five RocksDB adapter cases and three Masstree adapter cases pass,
with strict Clippy for all five packages. The initial capacity fixture assumed
native thread registration slots were recycled. The corrected test checks 256
failed read-lane captures and a fresh capture on the original worker; an
intermediate test-only API typo is also retained in the logs. Production did
not change. `sql-independent-views-qualified-01.json` records this evidence.
Commit `adefd0bf7` adds the view API after the KV bridge in the isolated chain.
Its inventory is 172,020 Source and 358,496 Total LOC. The composed candidate
passes a both-engine all-target KV build check in
`sql-catalog-view-composition-check-01.log`. This API alone does not implement
distributed per-alias views or SQLite ATTACH timing.


The Masstree combined gate passed all 179 native, eight replication and eight
distributed histories. Its differential suite stopped when the 728-statement
trigger-policy matrix exceeded 180 seconds, after 637 successful comparisons.
`sql-catalog-page-masstree-differential-timeout-01.json` preserves the binary,
input identity and evidence directory. The same binary then passed every
statement in 78.5 seconds, recorded by its `timeout-control-01.json` companion.
The differential deadline now matches the native suite's bounded 600 seconds.
Inputs11 freezes 273 files, adding the CI entry and fresh-process runner to the
previous 271; production and assertions remain unchanged. All 36 differential
histories rerun before KV, Clippy and the selected corpus. No timeout is counted
as a pass. Mainline fetch and no-op merge15 still find `8fbd65013` included,
with all 273 root input hashes unchanged.

The distributed alias-view candidate freezes 74 inputs in
`sql-catalog-views-inputs-01.json`. Its 183 protocol checks, strict Clippy and 14
native histories on each engine pass. Histories cover independently timed
aliases of the same catalog, bounded forward/reverse paging, capacity refusal
that preserves writer modes, exact scope/transaction identity, stale-round
cancellation and lost capture/check/confirm/cancel replies. The original
transaction remains the sole cleanup authority. An initial compile check found
that the verified `Round::new` returns `Option`; the client now handles that
refusal explicitly. All 181 runtime regressions and strict KV Clippy with both
engines pass. All 97 KV histories also pass. Native mutations remain refused while alias views exist until catalog-local
writer adoption is implemented. These APIs are not yet exposed through SQL.


Inputs02 adds one native composition test after the inputs01 regressions finish.
It pauses owner1 before capture, publishes across both owners, then requires
certification to reject the mixed old/new cut. The old alias stays usable, and a
later capture sees the publication under the same transaction ID. The test and
strict Clippy pass on both engines; production and the previous 14 tests are
unchanged. The earlier test binaries are preserved under
`/build/evidence/sql-catalog-views-inputs-01`.
`sql-catalog-views-qualified-01.json` binds all 75 inputs, logs and both binary
generations: 183 protocol, 15 native cases per engine, 181 runtime regressions
plus the additional control, and 97 KV histories. Commit `68a7dfbbf` records the
checkpoint, with local branch `feature/turso-catalog-contracts` preserving the
isolated chain. Its component census is 172,698 Source and 359,815 Total LOC.
The candidate remains separate from the root TEMP/schema checkpoint while that
checkpoint's Masstree qualification runs. Full SQLite compatibility is not yet
complete.


The repeated Masstree differential gate passes all 36 cases. All 89 KV histories
and strict Clippy also pass. `sql-catalog-page-masstree-adapter-qualified-01.json`
binds 179 native, eight replication, eight distributed, 36 differential and
89 KV results to inputs11, with binary hashes and explicit inheritance for the
unchanged earlier suites. The 2,771-case selected corpus is now running in
`/build/runs/20261201T155741-Mc2mF5` and passes all 2,771 cases, with one existing
custom-types extension skip. `sql-catalog-page-masstree-qualified-01.json`
binds that result; `sql-temp-schema-qualified-01.json` records the completed
two-engine TEMP/schema/page-size checkpoint. All 273 frozen inputs, selected
fixture hashes and the applied Turso tree match after completion.
Mainline fetch and no-op merge16 again find `8fbd65013` included, with all 273
root input hashes unchanged. Root compiled inputs and Turso tree remain frozen.

The completed TEMP/schema checkpoint is committed at `8136a67d9`. Its subsequent
merge of the catalog chain through `17a855119` preserves metadata bootstrap and
multi-catalog sessions. The initial composition build caught a scalar scope
passed to the enlarged scope-set type. The correction preserves the original
scope as a singleton. `sql-catalog-composition-inputs-02.json` freezes 350 files;
the complete adapter gates are running on both engines. The first failed build
is retained in `sql-catalog-composition-merge-failure-01.json`. This merge is not
yet qualified or committed. Mainline fetch and no-op merge17 include `8fbd65013`.

The isolated publication registry is qualified in
`sql-catalog-publication-qualified-01.json`, followed by its borrowed batch
extension in `sql-catalog-atomic-qualified-01.json`. Commits `17a855119` and
`49c608181` record these contracts. Commit `7b5823dcf` adds native Masstree
publication tracking. `sql-masstree-catalog-qualified-01.json` binds 41 inputs,
the native archive and test binaries to 63 component and 31 wrapper passes,
including nine new catalog cases and strict Clippy. Initial development caught
a private test API call and an incorrect assumption that successful unlock
reopened a poisoned native table. The final code fences catalog markers after
native installation failure, and the test requires continued refusal after
unlock. These component results do not qualify SQL alias writes or the current
root composition.

Commit `191825790` adds RocksDB publication tracking through native batch plans
and exact row-lock ownership. Its 55 component tests pass, including nine new
catalog cases. Both engines also pass the 15 distributed alias-view histories
with their publication implementations composed, plus strict runtime Clippy.
An import used only by fault injection needed the matching feature guard in
production builds. Inputs02 records that import-only change and inherits the
unchanged executable tests from inputs01; default and test-hook RocksDB Clippy
pass afterward. `sql-rocks-catalog-qualified-01.json` binds 30 component inputs,
and `sql-catalog-publication-runtime-qualified-01.json` binds 130 composition
inputs. The root's longer SQL gate still covers only the pending merge through
`17a855119`. Native bounded catalog views, read dependencies and writer adoption
remain required before enabling SQL alias writes.

Commit `d03b9eb11` pairs catalog markers with physical views. Both engines bind
one table and prefix before capture and reject reads outside that scope. Old
views remain readable after publication, while scoped currentness changes.
Partial capture failures release both capacity reservations; clones retain one
reservation. RocksDB checkpoint replacement invalidates old views, and Masstree
keeps its physical table identity and cached affine read lane.
`sql-bounded-catalog-qualified-01.json` binds 194 source inputs, both native
archives and test binaries to 144 default and 173 protocol core cases,
60 RocksDB, 63 Masstree and 37 wrapper cases. All strict Clippy checks pass.
Thirteen new cases exercise these contracts. Runtime routing through the new
bounded storage interface is the next integration step. Writer adoption remains
unfinished. The separate root composition gate still covers the merge through
`17a855119`, with RocksDB native, replication and distributed suites passed and
the differential suite in progress.

The root RocksDB composition gate now passes all 179 native, eight replication,
eight distributed, 36 differential and 100 KV cases, with strict Clippy. The
Masstree composition gate has started. Fetch19 and the isolated no-op mainline
merge still include `8fbd65013`; all 350 root and 194 bounded-view input hashes
remain unchanged.

The runtime candidate retains the new bounded catalog handles through capture,
point reads and scan paging. Its two-owner mapping test distinguishes logical
SQL table51 from physical table1 and passes on both engines. An initial test
fixture chose an invalid physical log ID and was corrected to the schema's
canonical ID. Strict Clippy also caught an obsolete scan helper, which was
removed. `sql-bounded-catalog-runtime-inputs-01.json` freezes 344 files for the
storage conformance and complete runtime regressions now running.

Eight further SQLite reference histories are retained in
`/build/sql-catalog-writer-adoption-probe-01/reference.json`, using the same pinned
oracle. WAL permits a fresh alias to write while another alias retains older
rows, including after a refused write through the stale alias. Both journal
modes refuse two writer aliases for the same physical catalog, even for disjoint
rows. ROLLBACK TO preserves alias read snapshots and reader exclusion. These
raise the required attachment reference histories to 24; they do not qualify the
unfinished Mako writer-adoption implementation.

The bounded runtime candidate is committed at `63dda4459`. Both engine profiles
pass all 183 runtime cases, including 16 alias histories that select and assert
the requested engine. Seven RocksDB and five Masstree adapter cases, the storage
model contract and strict Clippy also pass. The qualification record
`sql-bounded-catalog-runtime-qualified-01.json` binds all 344 input hashes and
five test binaries. Component census is 173,981 Source and 363,149 Total LOC.
This checkpoint and `d03b9eb11` remain in the isolated catalog branch while the
root's Masstree composition gate runs. The root RocksDB composition record is
`sql-catalog-composition-rocksdb-qualified-01.json`.

The isolated RocksDB alias checkpoint is committed at `50373f424`. All 81
component cases pass, including 21 new histories for scoped writer adoption,
independent aliases, native OCC, rollback, limits and recovery. Default and
test-hook strict Clippy pass. The result is bound to 196 source files and native
artifacts in `sql-catalog-transactions-rocks-qualified-01.json`. Component
accounting is 174,611 Source and 364,474 Total LOC. The
[alias checkpoint](catalog-aliases.md) distinguishes these native results from
the remaining runtime, Masstree and Turso integration work.

The root Masstree composition gate now passes 179 native, eight replication,
eight distributed and 36 differential cases. Its 100-case shared-KV suite and
strict Clippy remain in progress. These root results cover the pending merge
through `17a855119`, not the later isolated commits.

Commit `789d63674` adds checked native writer ownership to the existing scoped
publication records. Masstree guard and borrowed-ticket owners remain visible
until physical cleanup. The gate passes 148 default and 177 protocol core tests,
81 RocksDB, 66 Masstree and 37 wrapper cases, with strict Clippy. Seven cases are
new; the record is `sql-catalog-owner-qualified-01.json`. Source/Total accounting
is 174,684/364,754. Masstree alias read/write operations remain the next step.

The root composition gate has now passed on both engines, each with 179 native,
eight replication, eight distributed, 36 differential and 100 shared-KV cases,
plus strict Clippy. `sql-catalog-composition-qualified-01.json` binds the two
engine records to the same 350 frozen inputs and packaged frontend tree. The
pending merge through `17a855119` preserves certified metadata reads and
multi-catalog begin; its scalar-to-singleton metadata fix is included. Fetch20
and the isolated no-op merge confirm mainline `8fbd65013` remains included. The
later catalog checkpoints retain their separate native/runtime qualification.

The full composition is committed at `224e2e862`. The next merge brings the
remaining catalog chain through `789d63674` into the feature branch. Its only
conflicts were generated accounting data, now regenerated to 174,992 Source and
366,833 Total LOC. Native code matches all 196 qualified inputs. The 326 runtime
inputs match the isolated test checkout exactly. The follow-up gate freezes
612 inputs in `sql-catalog-native-merge-inputs-01.json` and runs 16 runtime alias
cases and eight SQL snapshot/concurrency/rollback/restart histories per engine,
plus strict SQL Clippy. This focused integration check does not replace or
relabel the preceding full SQL qualification.

The follow-up merge gate passes all 16 runtime alias cases and eight focused SQL
histories on each engine, with strict SQL Clippy. The packaged Turso tree is
unchanged. `sql-catalog-native-merge-qualified-01.json` binds those results to
612 inputs, the equivalent runtime source and binaries, and the prior native
and full SQL records. The qualified native catalog chain is now integrated into
the root feature worktree. Masstree alias operations and distributed writer
adoption still need implementation before the shared-KV and Turso ATTACH path
can be qualified.

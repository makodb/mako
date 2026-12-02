# Turso SQL processing over Mako

Use Yesquel's separation of SQL processing from transactional storage. Turso
parses, plans, and executes SQL. Mako owns distributed key-value data,
concurrency control, sharding, replication, durable commit, and recovery.
Replace Turso's persistent table and index backend above its pager. Ordinary
SQL tables must use Mako transactions directly.

The existing RocksDB-compatible API remains supported. Both APIs will share
one supported transaction interface and the existing Mako runtime. New logic
is Rust. The target is full SQLite SQL and application API compatibility;
intermediate demonstrations do not establish that compatibility.

Status: implementation active; phases 0 and 1 passed. Transaction, storage,
recovery and compatibility closure remain in progress.
Branch: `feature/turso-sql`.
Mako baseline: `f5726dcfb5720d55e41345dfd86d84a00fbc9709`.
Turso source baseline: `a574b02af3fd637a620b62525c6b62250c887654`.
The Turso revision is pinned in `dependencies/turso/pin.toml`; the unmodified
core and SQL regression suites passed with Mako's toolchain. See the
[baseline evidence](../testing/turso-sql/baseline.md).

## Current work

Patch 0073 is qualified on `feature/turso-sql-aggregate`, with frontend tree
`2d6b4eb9d9bd62b6db029364ce11e62c8770c987`. It implements ordinary C aggregate callbacks and
`sqlite3_aggregate_context` with separate registration and per-group ownership.
Explicit SQL finalization calls the finalizer once, including on empty input.
Error and interruption cleanup finalizes only contexts whose callback made a
positive context-size request, matching SQLite. Registrations preserve arity,
replacement/removal, access flags, metadata and user-data destruction.

All 157 aggregate observations match pinned SQLite. These cover grouped and
empty input, DISTINCT/FILTER/ORDER BY, typed values, registration, ownership,
errors and allocation-sensitive cleanup. All 3,316 retained C comparisons pass
again on the final candidate09 binding. The unchanged core retains the full
frontend gate: 24,162 SQL passes with 873 existing skips, core 1,874 with nine
existing ignores, binding 11, provider 1, extensions 44, lifecycle 49, logical
storage 178, dialect 36, CDC 82 and ALTER 15. The final binding repeats its
11 unit tests, provider test, four Mako ownership tests and strict checks.

Both engines pass the complete candidate08 native gate, with 38 fresh-process
cases and 3,457 exact C observations each. A later allocation probe found nine
cleanup-count mismatches when an aggregate failed without requesting context.
Candidate09 changes two binding files to fix that behavior. Both engines then
repeat all eight aggregate process cases and 157 observations, plus ownership,
strict Clippy, C/C++ header and production dependency checks. The other 31
native cases retain their full-run evidence from candidate08; core/runtime
sources and their C fixtures are unchanged. The final source inventory has
1,044 inputs. The default native suite now includes 39 cases.

The new aggregate cases also exposed out-of-memory result-code loss and
premature constant-function evaluation. Patch 0073 preserves SQLITE_NOMEM and
evaluates constant function expressions at their first use, retaining the
result in a private register. Explicit requests for evaluation on each use
still take precedence; PostgreSQL keeps its previous policy. Twelve new SQL
cases pass, with five failing on the prior patch72 runner. Candidate06's full
corpus exposed a custom-type array decoder regression; candidate07 fixed it.
Candidate08 corrected strict binding lint errors. All failed runs remain
recorded with their source and executable identities.

Next, implement window callback registration, value and inverse operations.
The separate 30-case baseline records the current window-registration stub
aborting, and a 16-case SQLite registration matrix fixes the expected callback
pair and ownership rules. Broader application, Mako corpus and recovery gates
remain required for full compatibility.

The integration branch is current with `origin/mako-dev` at
`ad12db5ee44e65f4ed26704054bb92e2a2c49ccb`; mainline check59 required no merge
changes and verified all 1,030 recorded source inputs. Continue fetching and
merging mainline at stable checkpoints.

Patch 0072 is qualified on `feature/turso-sql-projection`. Candidate06
has frontend tree `b5d6ced660fc5fc6bc1e14540421a20766acb888`. It removes
unused scalar results from ordered subqueries, UNION ALL and CTEs, combines
every shared CTE consumer's column demand, and propagates demand through plain
nested projections. Redundant inner sorts are removed only when their consumers
permit it. LIMIT, explicit materialization, generated window inputs and
order-sensitive aggregates retain their required evaluation.

All 632 targeted observations match SQLite's rows and result codes. The original
146 erroring-callback observations and all 220 ordering controls also match
callback counts. There are 22 count-only differences in the other comparisons;
they remain recorded and are not claimed fixed. A shared C fixture passes
610 exact observations on pinned SQLite and the standalone frontend, in six
groups. Draft regression02 passes the full 24,150-case corpus with 873 existing
skips, core 1,874 with nine existing ignores, bindings 11, provider 1, extensions
44, lifecycle 49, logical storage 178, dialect 36, CDC 82 and ALTER 15. The
packaged library passes the retained 936 C observations, four ownership tests
and strict Clippy. Both native engines pass all 31 fresh-process C cases and
3,316 exact observations, including the 610 new projection observations,
plus four ownership tests, strict Clippy, C/C++ headers and the production
dependency audit. The 1,029 frozen source inputs match the qualified frontend.

The earlier distributed local-participant timeout remains unresolved. Local
request failures now distinguish an expired wait from a disconnected reply
channel and record the action, transaction identity, sequence and wait times.
The runtime's four channel tests and strict library Clippy pass. The targeted
lost-commit history passes on Masstree in 17.94 seconds and RocksDB in 26.57
seconds, with database histories and thread wait-state samples retained.
These results qualify the diagnostics, not a fix for the original timeout.
See the [distributed evidence](../testing/turso-sql/distributed.md#local-request-diagnostics).
Six subsequent isolated Masstree repetitions also pass with the same
instrumented executable and unchanged deadline/assertions. The original failure
remains open; these passing repetitions do not identify its cause. Preserve its
history and diagnostics while independent compatibility work continues. A new
reproduction attempt needs a concrete hypothesis or new evidence.

Candidate03 had a compile error in a slice pattern. Candidate05 incorrectly
removed an inner sort beneath a generated window query, producing four new
comparison mismatches, including two success/error mismatches. Their sources,
libraries where built, and logs are preserved. Candidate06 repairs the window
context and passes those controls. The earlier candidate02 passed the full
24,150-case corpus with 873 existing skips; that result does not qualify the
newer code.

Patch 0071 is qualified in `c5e51e3b7` and integrated in `58cd705af` with frontend
source tree `2c1ee47f707b30b5a2f459cb64b01cb6a048c529`. It carries
DIRECTONLY/INNOCUOUS through callback registration, implements trusted_schema,
and checks the owning catalog when schema expressions are compiled. Cached
schemas retain their load status; cold malformed schemas report corruption
before use-time access errors. Ordinary unused scalar view projections no
longer evaluate callbacks after access checks have passed.

The current standalone comparisons match all 400 main/TEMP origin observations,
270 cached-schema scenarios, 12 cold/cached schema histories, 68 setting and
nested-object scenarios, and 186 generated-column/default/FK scenarios. The
latter uncovered access errors around indexed virtual columns and UPDATE
replacement defaults, plus repeated virtual-column evaluation in DELETE
RETURNING. The corrected build matches all of those observations. The expanded
shared C fixture now contains 1,770 access observations across fourteen native modes after partitioning the original four groups.
The preceding candidate06 passed all 1,770 access observations, 936 retained
C observations and the broad frontend regression. Its full corpus run then
failed 118 window queries, with 24,032 passes and 873 existing skips. The failed
run is retained in `sql-function-access-corpus-failed-01.json`.

Candidate07 repairs the missing use metadata for generated window inputs.
Pruning now follows an explicit dialect policy; SQLite opts in, while custom
dialects retain expression evaluation. The same access comparisons pass again.
All 833 cases in the affected window files, 1,770 access C observations and
the complete frontend regression pass on 1,026 frozen inputs. All 64 randomized
C scenarios pass. Full corpus02 passes all 24,150 cases with the same 873 existing skips.
Native01 hits the 180-second per-test limit in the 270-scenario cached-access
group; its exact artifacts and history are retained. Test-only changes split
the 1,770 observations into 14 groups and stream output before waiting, retaining
the same assertions and deadline. Full and split C fixtures match without
omissions or duplicates. Native02 passes all 25 cases and 2,706 observations
on each Mako engine, plus four ownership tests, strict Clippy, C/C++ headers
and the production dependency audit. Its 1,026 tested source hashes match the
integration. Mainline check55 found no new commits beyond `ad12db5ee`.
An expanded 146-case projection probe records 56 callback-count differences.
An erroring callback turns 48 of those observations into success/error
differences. The next checkpoint addresses unused expressions with ORDER BY,
CTEs, UNION ALL and scalar subqueries; join/CTE plan count differences remain
separately recorded. The packaged checkpoint handles only simple projections.
The separate projection work above extends that scope. Its code is not part
of patch 0071 or native02 qualification.

A focused logical-storage test passes 16 query/repair scenarios after a failed
schema load, including constant views, EXPLAIN, table_info and optimized-away
row reads. Its source and executable are retained in
`sql-schema-no-rows-qualified-01.json`. This is model coverage, separate from
native Mako qualification.

Patch 0070 is qualified in `f7d2cf75d` and integrated in `f5982db37`.
It carries `SQLITE_DETERMINISTIC` into callback registration, validates generated
columns and indexes against each connection's functions, and follows SQLite's
schema-cache error timing. Failed logical schema loads remain marked until a
registration or schema repair permits a successful reload. The packaged build
passes 936 shared C observations against SQLite 3.50.4 and the full frontend
regression gate. The unchanged native Turso SQL corpus passes 24,150 cases with
873 existing skips; all 64 randomized C scenarios pass. Both RocksDB and Masstree pass all 11
fresh-process C cases, 936 observations and their component/audit checks. The final source tree is
`49db1d39fa1257384435c4a05e53f7ea414517f9`, with 1,013 frozen inputs.

The logical regression, window-diagnostic and first native schema-cache failures
remain preserved with their exact binaries and histories. Native coverage of
the expanded no-row failed-load queries remains pending. Full compatibility
remains open.

Patches 0067 through 0069 and Mako's SQLite dialect delegate are qualified.
They add 342 pinned SQLite observations for builtin overrides and registration
arity rules, bringing the production C consumer to 520. Both engines pass all
six fresh-process C cases, four ownership tests, strict Clippy, C/C++ headers
and the production dependency audit against 1,006 frozen source inputs.
The first native run exposed the missing dialect delegate; its executable,
C consumer, production library, partial output and history are preserved.
The corrected run passes on both engines.

A separate repair addresses earlier custom-dialect rename and CDC COMMIT
regressions, including asynchronous completion. Frontend checks and the 64-case
randomized C oracle pass. The native Turso corpus has 24,148 unchanged passes
and two corrected arity-fixture passes, with 873 existing skips and the original
failed run preserved. Five native CDC transaction histories and strict SQL
Clippy now pass on both engines against 1,007 source inputs. They cover busy
commit/retry, deferred constraints, sibling writers, read-only completion and
uncertain commit identity. The active implementation step after patch 0070 is SQLite function access
policy. The earlier flag baseline retained 18 differences across 58 observations;
the determinism cases now pass, while access-policy gaps remain.
Full Mako corpus and application API closure remain open.
See the [function-resolution evidence](../testing/turso-sql/c-api-function-resolution.md).

The C binding through patch 0066 passes six fresh-process cases on each engine.
The standalone application links the production shared library and matches all
178 pinned SQLite observations. Four Mako ownership tests, strict Clippy,
C/C++ header checks and the production dependency check also pass. The record
`sql-capi-step-errors-native-qualified-01.json` freezes 992 inputs at `8ba85d1c4`.
These callback replacement, arity overload and terminal-step fixes are integrated.

The native failure case verifies that neither a completed write nor a failed
COMMIT can execute again after an uncertain outcome, before or after resolution.
Frontend checks pass 1,874 core tests, with nine existing ignores, 44 native
extension tests, 49 lifecycle tests, 175 logical-storage cases and 64 randomized
C oracle scenarios. See the [step-error evidence](../testing/turso-sql/c-api-step-errors.md),
[overload evidence](../testing/turso-sql/c-api-function-overloads.md) and
[replacement evidence](../testing/turso-sql/c-api-function-replacement.md).
Function flags, encoding preferences and aggregate/window callbacks remain open
alongside the wider SQL and application API gates.

The attachment corpus passes on both engines at `652878bd7`: 159 cases pass,
with one existing materialized-view capability skip. Both runner tests, strict
Clippy and the production dependency check also pass. The qualification freezes
995 inputs and records the unchanged upstream selection in
`sql-attachment-corpus-qualified-04.json`. The broader SQL corpus remains open.

The combined gate now includes all 300 native, eight replication, eight
distributed, 36 differential and 148 KV histories per engine, plus strict SQL
Clippy. Its Masstree distributed result includes a retained failure and one
passing diagnostic replay. A read after resolving a lost commit reply failed
with a local participant deadline. The original history and executable are
preserved; its cause is unresolved. `sql-combined-capacity-qualified-04.json`
records the completed remaining checks and inherited evidence. This is not a
failure-free run or a production fix for the deadline.

The shared catalog alias, connection membership and retained-successor contracts
are qualified on both storage engines and merged into `feature/turso-sql`.
Mainline `ad12db5ee` is merged in `736ef5ce0`; fetch54 found no newer commits. The older local `mako-dev` is already an
ancestor of the remote and feature branches.

The merged core passes 630 tests, 19 RocksDB facade models and strict Clippy.
All 171 upper stages pass within the unchanged 300-second limit; dynamic Raft
proofs and 33 rejection controls also pass. Native composition passes 242 runtime
and 144 KV histories per engine, 36 RocksDB facade process cases and 57 staging
models. Evidence is in `sql-mainline29-proofs-qualified-01.json` and
`sql-mainline29-native-qualified-01.json`.

The main-catalog SQL gate passes on both engines against 685 frozen inputs.
Each engine passes 179 adapter, 8 replication, 8 distributed, 36 SQLite
differential and 144 KV histories, plus strict SQL Clippy. The aggregate record
is `sql-main-alias-qualified-04.json`. The immutable alias range cache passes
92 RocksDB component tests and brings the large SQL history within its original
deadline. The main alias routing and cache checkpoint `95770a01f` is integrated
into this branch; composition with the attachment chain remains required.

The original Masstree replication run failed during initialization before its
injected failure. The unchanged binary passes that case on replay, and all
remaining full suites pass. The failure and diagnostic are retained in
`sql-main-alias-masstree-qualified-04.json`; no production fix is claimed for
that initialization event. Process suites run serially because their listener
ranges overlap. Earlier missing-manager and port-collision failures remain
recorded too.

Persistent ATTACH execution is now integrated into `feature/turso-sql`. Configured catalogs share one Mako transaction owner. Data, metadata,
journal settings and integrity checks select the catalog; schema rollback and
cursor invalidation are per catalog. The first frontend checkpoint passes 32
focused histories per engine, 168 logical models and strict SQL Clippy.
Patch 0050 adds preparation-time schema refresh. It preserves an existing
catalog view or completes a separate schema probe without capturing parent data.
Its 695 frozen inputs pass 39 focused histories per engine, 168 models and strict
SQL Clippy. The records are `sql-attachment-frontend-qualified-01.json` and
`sql-schema-lookup-qualified-01.json`. These focused checks do not replace the
complete SQL regression gate after integration.

Patch 0051 passes all 32 persistent attachment reference histories, preserving
484 SQL steps and every connection's transaction state. Attached logical access
no longer captures an unread main catalog, and DETACH returns SQLite's error for
a busy catalog. Twenty additional SQL variants cover lazy main reads after
attached queries, pragmas and DDL. The combined checkpoint passes 73 focused
histories per engine, 168 models and strict SQL Clippy against 940 frozen inputs.
Evidence is in `sql-attachment-matrix-qualified-01.json`.

The attachment checkout also includes current mainline through merge `f3941a723`.
All 171 upper stages pass in 248.61 seconds under the original 300-second limit.
The merged KV composition passes 145 histories per engine, 57 staging models and
strict KV Clippy against 660 frozen inputs. The records are
`sql-attachment-mainline-upper-qualified-01.json` and
`sql-attachment-mainline-kv-qualified-01.json`.

Patch 0052 checks connection health before preparation and every statement step.
An uncertain persistent outcome blocks constant SQL, private statements and
retained TEMP cursors under the original transaction identity, even after
external resolution. The check opens no data view and preserves savepoints.
Its 942 frozen inputs pass 90 focused native histories per engine, 168 models
and strict SQL Clippy. The original failing constant-preparation case is kept
with `sql-connection-health-qualified-01.json`.

Patch 0053 adds connection-private `:memory:` and empty-name attachments.
Twenty-five SQLite reference histories cover 326 steps, including lazy main
capture, schema/savepoint rollback, readonly permissions and journal modes.
Unqualified journal transitions finish each catalog separately and preserve
an earlier success when a later catalog is busy. Four further native histories
cover exact names, isolated connections, schema reuse and uncertain completion.
The checkpoint passes 119 focused histories per engine, 170 logical models and
strict SQL Clippy against 946 frozen inputs. Its record is
`sql-private-attachments-qualified-01.json`.

Patch 0054 places the failure check at the common compilation entry point.
Direct query, consume and batch APIs now reject failed connections before
returning statements or applying compilation-time settings. Three native
regressions reproduced returned statements and changed query/constraint settings
after an unknown commit. A model reproduced the bypass after a private completion
failure. The corrected source passes 18 focused histories per engine, 170 models
and strict SQL Clippy against 947 frozen inputs. The preserved failures and final
results are in `sql-compile-health-qualified-01.json`.

The corpus runner now accepts a separate listener range. Its two native tooling
tests and strict Clippy pass on each engine; three invalid-range controls fail
as intended. The 160-case upstream attachment selection has 154 passes, five
failures and one materialized-view capability skip on each engine. The record is
`sql-private-attachment-corpus-discovery-01.json`; this is a failing discovery
run, not corpus qualification.

The private attachment and compilation-health commits are integrated into
`feature/turso-sql` through `29b8e3296`. The earlier combined run at `718a53fec`
passes all 250 RocksDB adapter histories, eight replication histories and eight
distributed histories. It stops during SQLite differential comparison when
`view_trigger_error_policies_preserve_sqlite_statement_boundaries` receives
`Transport: connection maintenance deadline` at step 685. Nineteen differential
histories had passed; KV, strict Clippy and Masstree were not reached.

The exact unchanged failing binary passes that history in 103.48 seconds after
the corpus processes finish. Its evidence is
in `sql-combined-attachments-failed-01.json`, with the replay recorded in
`sql-combined-view-trigger-replay-01.json`. Two deterministic native regressions
now reproduce budget exhaustion invalidating completed connections and retained
readers before any renewal request starts. Background maintenance now defers
unsent work; actual request failures still invalidate the original handles.
Foreground deadlines remain errors, and a partial renewal does not advance the
retained reader's renewal timestamp.

The changed core passes 636 tests and strict Clippy. All 171 upper stages pass
in 273.29 seconds under the unchanged 300-second limit. All 148 KV histories
pass on each engine, together with 57 staging models and strict runtime/KV
Clippy against 948 frozen inputs. The record is
`sql-maintenance-budget-qualified-02.json`. The first RocksDB run passes 45
cases, then a paused successor history hits its rendezvous deadline while
another native suite runs. The exact
archived binary passes alone in 0.82 seconds. The failure and replay are retained
in `sql-maintenance-budget-failed-01.json` and
`sql-maintenance-budget-replay-01.json`. Remaining native work runs serially;
no separate production fix is claimed for that scheduling failure.

Patch 0055 is integrated through `58ee7191d`. Private page controls and main
admission for change capture pass 127 focused histories per engine, 172 logical
models, 50 pinned SQLite steps and strict SQL Clippy. Production feature checks
found missing guards on two test-only paths; both engine feature sets compile
after adding the guards. Record `sql-private-pager-qualified-03.json` explicitly
inherits the unchanged native test bodies from record 01.

The logical allocation checkpoint is integrated with patch 0056. It passes
50 storage tests and strict Clippy, 175 logical models, 1,874 core tests and
24,150 native SQL cases. Nine existing core ignores and 873 SQL skips remain.
Both Mako engines pass 24 affected native histories and strict SQL Clippy.
Ten pinned SQLite histories preserve all 202 reference steps. Evidence is in
`sql-capacity-qualified-02.json` and
`sql-capacity-frontend-native-qualified-02.json`, tied to 952 frozen inputs.

The first native run exposed FULL rolling back too much for a trigger/RETURNING
statement. The corrected path preserves earlier work when a statement journal
can undo only the failing statement, and rolls back the transaction otherwise.
The original failing executable and history remain in
`sql-capacity-failed-01.json`. The model now compares eight trigger, RETURNING
and conflict combinations directly with SQLite.

The combined composition gate at `f8c302867` passed 93 RocksDB SQL histories,
then stopped on Busy during journal-mode preparation. The exact executable
passed that case on replay; no cause or fix is established for the original
failure. Later diagnostic matrices exposed a generic coordinator-abort message
and an UnknownCommit after a local completion deadline. Original identities,
failed histories and executable archives are preserved. The attachment corpus
queue stopped before execution.

Confirmed-abort errors now retain their original failure in the message without
changing result codes or recovery behavior. A lost-prepare-reply regression
fails before the change and passes on RocksDB and Masstree; six existing
uncertain-outcome histories and strict runtime Clippy for both feature sets
also pass. Evidence is in `sql-abort-cause-qualified-01.json` against 955 inputs.
See [the failure and diagnostic record](../testing/turso-sql/abort-diagnostics.md).
This change improves diagnosis; it does not fix the intermittent matrix failures.

All six journal matrices and SQL strict Clippy pass with the permanent diagnostics
on both engines, recorded in `sql-journal-final-qualified-01.json`. Recovery on
a copy of the original uncertain-Commit history exposed reuse of a closed cached
RPC connection when the CLI restarted. The runtime now replaces closed clients
before sending a new request, preserving the endpoint and original deadline.
Five RPC tests, including a failing negative control, and strict runtime Clippy
pass. Three fresh CLI processes resolve the original Commit, read sum11/WAL,
then resolve Commit again. The original history is unchanged. See
[the reconnect evidence](../testing/turso-sql/reconnect.md) and
`sql-reconnect-qualified-01.json`. This does not establish the cause of the
earlier local completion deadline or original Busy.

The next combined run passes all 300 RocksDB native SQL histories, then stops
when the replica suite cannot bind the old leader's endpoint during restart.
The new leader had already verified the acknowledged rows, indexes and schema.
An unchanged replay passes; the socket owner at the original failure was not
captured. The replica fixture selected listeners inside Linux's ephemeral range,
where outgoing connections can take a port while its server is down. It now
excludes the actual kernel ephemeral range and records its selected endpoints.
All eight replica histories and strict Clippy pass on both engines against 955
frozen inputs. Production code is unchanged. See
[the replica port evidence](../testing/turso-sql/replica-test-ports.md).

The continuation retains the completed RocksDB native and both replica results,
runs the full Masstree native suite, and finishes the remaining composition
checks. The separate attachment selection then passes on both engines. Keep the
Masstree distributed deadline open despite its passing replay. Continue native
C API qualification, the broader Mako corpus, recovery, sanitizer and
performance/package gates. Full SQLite compatibility is incomplete.

The experimental C binding adds `mako-sql-capi` to the existing SQL component.
Patch 0057 gives the C entry points an external open provider; patch 0058 reports
an unavailable backend as SQLITE_IOERR. Exact registered catalog names reuse a
caller-owned Mako runtime. Statements retain the original connection through
close_v2, and copied diagnostics retain outcome authority after SQL handles
close. Four engine-free ownership and registry cases pass. The prepare regression
reproduces a second C error conversion losing SQLITE_IOERR; patch 0059 corrects
that path while preserving the original outcome identity and failure fence. A separate C caller also reproduces argument-width bugs in sqlite3_bind_int and
sqlite3_malloc64. Patch 0060 corrects both signatures and the allocation ceiling;
all ten observations now match pinned SQLite. Patch 0061 then preserves statement
errors through cleanup, avoids evaluating unread rows, and prevents cleanup
from retrying busy writes after a lock is released. All 28 lifecycle and nine
busy-write C observations match pinned SQLite, with the ten scalar controls
still passing. The native C consumer includes these shared regressions. See the
[cleanup evidence](../testing/turso-sql/c-api-cleanup.md).
Runtime and catalog C handles pass their two-engine native checks. Patch 0062 adds
failed-open handles without creating a SQL engine connection. They retain the
opening diagnostic and original Mako outcome authority through unregistering,
subsequent opens and independently copied errors. Three shared C scenarios
match pinned SQLite; the 47 existing C observations, 11 default unit cases,
one provider case, four Mako ownership cases and strict Clippy pass. This
checkpoint is included in the qualified 75-observation native consumer. See the
[failed-open evidence](../testing/turso-sql/c-api-failed-open.md).
Private/URI opens, C attachment configuration and the complete C API
inventory remain required. See the [binding draft](../../sql/mako-sql-capi/README.md).

Patch 0063 fixes scalar callback isolation and ownership. A 25-case C comparison
found 15 failures in the preceding frontend: a second connection could replace
the first connection's callback, destructors ran prematurely or never ran,
active statements could change callbacks mid-execution, removal did nothing,
and a process-wide pool limited registrations to 32. The binding now uses
Turso's existing per-registration context owner and refuses active replacement
or removal. All 25 cases and the preceding 50 C observations match pinned SQLite.
Default C 11, provider one, Mako ownership four and strict Clippy pass. The
initial Mako check stopped during manifest loading because the new worktree
lacked the committed Lion submodule; initializing that exact pin allowed the
unchanged source to pass. See the
[callback ownership evidence](../testing/turso-sql/c-api-function-ownership.md).
The consolidated native candidate passes all six cases on each engine, including
the production C consumer and all 75 observations. The subsequent replacement,
arity and terminal-step checkpoints also pass on both engines and are integrated.
Builtin overrides,
function flags and aggregate/window callbacks still need compatibility closure.

The initial capacity reference is retained in
`/build/sql-main-page-limit-reference-01/reference.json`. Four histories cover
50 steps. A page limit belongs to one connection, survives transaction rollback
and resets on reopen. A foreign connection can grow the database beyond that
limit; the next limit query raises it to the observed database size. SQLITE_FULL
rolls back the failing statement when a statement journal exists, or the whole
transaction otherwise. Freed pages can be reused without raising the allocated
page count. The provider needs transactional allocation accounting,
free-space reuse and a distinct full-database error before exposing the setter.
The logical storage format also needs to define its allocation units explicitly;
its KV objects are not SQLite file pages. See SQLite's
[page-limit contract](https://www.sqlite.org/pragma.html#pragma_max_page_count).

## Architecture and ownership

```mermaid
flowchart TD
    App[SQL applications] --> Turso[Turso parser planner and executor]
    Turso --> SQL[Mako SQL catalog records and ordered cursors]
    SQL --> KV[Shared transactional KV client interface]
    Rocks[RocksDB compatible applications] --> Facade[mako-rocksdb]
    Facade --> KV
    KV --> Runtime[Mako distributed transaction runtime]
    Runtime --> Storage[Storage adapters sharding Raft and recovery]
```

Yesquel reused SQLite's query processor and implemented its storage operations
through transactional ordered maps. Its `dtree.cpp` provides an example of the
replacement boundary. Reuse that separation, not its old SQLite version or its
entire distributed tree implementation. Mako already supplies distributed
transactions and ordered storage. [Yesquel paper][yesquel-paper],
[Yesquel storage implementation][yesquel-code].

Turso has a `CursorTrait` and supports alternate cursor implementations, but
the trait exposes a concrete `Pager`. Its transaction, savepoint, and DDL
operations also call its pager or MVCC store directly. The implementation
therefore needs a persistent storage abstraction beyond the cursor trait.
[Turso cursor interface][turso-cursor], [Turso executor][turso-executor].

| Responsibility | Owner |
| --- | --- |
| Parsing, planning, bytecode, expressions, functions, SQL constraints and triggers | Turso |
| SQL catalog, logical table/index IDs, record interpretation, comparison rules, cursor adaptation | Mako SQL adapter with Turso types where appropriate |
| Transactional reads and writes, read consistency, savepoint storage effects, commit outcome | Shared Mako transaction interface |
| OCC, distributed prepare and decision, fencing, routing, migration, persistence, Raft | Existing Mako runtime and components |
| Sort buffers, ephemeral indexes, connection-private temporary data | Local execution storage, with correct SQL rollback semantics |

Turso's persistent MVCC store, WAL, page cache, checkpointing, and file locks
must not govern Mako-backed user data. Existing Turso storage can remain for
temporary execution and differential tests. Temporary state must never become
the sole copy of committed SQL data or schema.

Multiple SQL connections share runtime resources and own distinct transaction
sessions. Opening a connection must not start another shard server. Support
embedded SQL processing first. Multiple application processes must reach the
same distributed transaction service without opening its live RocksDB files.
The gateway's existing auto-commit sessions are not a SQL transaction transport.

## Shared transaction interface

Start from `Backend` and `Session` in
[`mako-rocksdb/src/backend.rs`](../../crates/mako-rocksdb/src/backend.rs), and
reuse the production coordinator adapter in
[`mako-rocksdb/src/runtime.rs`](../../crates/mako-rocksdb/src/runtime.rs).
Promote the reusable client contract into a small `mako-kv` package if the
phase 0 dependency inventory confirms that split. Preserve existing Rocks API
signatures and behavior through adapters or re-exports.

This is a client transaction boundary. The existing `mako-storage-api` serves
physical storage participants and must not become a route around distributed
coordination. The SQL adapter must not manipulate private STO write sets,
native rows, Raft records, or routing state directly.

The shared contract needs:

- Explicit session ownership, begin, commit, abort, stable transaction identity,
  and resolution of uncertain outcomes.
- Point reads, absence reads, puts, deletes, and read-your-writes behavior.
- Ordered, bounded cursor pages with seek and reverse traversal. Retain the
  transaction and routing context across pages, including empty ranges and EOF.
- A defined read-consistency guarantee before results reach the SQL executor
  or application. Document when a transaction must abort and restart.
- Savepoint marks, rollback-to, and release for staged effects, with cursor
  invalidation and continued use of the outer transaction.
- Typed failures, capacity limits, cancellation, and explicit resource cleanup.

Keep engine workers on their owning threads. Turso may suspend and resume an
operation; an affine Mako transaction must remain on its worker. Resumption
must complete the original operation without submitting it twice. Cancellation
after possible commit must preserve outcome resolution and fencing.

## Decisions that must be resolved early

### Read consistency and transaction outcomes

The Rocks facade provides OCC transactions and relaxed historical HLC reads.
SQL needs a certified fixed view before returning rows. Determine what the
runtime guarantees on every read, across
shards, and across successive scan pages. Certification at final commit alone
does not prove that rows already returned by `sqlite3_step` form a consistent
view. A transaction-local cache alone does not establish that guarantee either.

Choose and qualify a read model before exposing general SQL results. If the
runtime needs a consistent read view, incremental validation, or retained
history, implement it in Mako's transaction layer with the corresponding proof
and history tests. Buffering one statement may help a restricted prototype,
but does not by itself solve multi-statement read transactions. Do not import
Turso's transaction manager or serialize all writers to avoid this work.

One SQL transaction uses one Mako transaction across its tables, indexes, and
attached logical databases within the same Mako cluster. Integrate Turso's
implicit autocommit statements, explicit transactions, deferred constraints,
and active-statement lifetime rules. Read-only transactions must also finish
with the required consistency checks.

Specify `BEGIN DEFERRED`, `IMMEDIATE`, and `EXCLUSIVE` individually. SQLite's
locking promises cannot silently become ordinary optimistic transactions.
Normal independent writers should remain concurrent; any explicit stronger
reservation mode must have a documented, tested implementation.

Map definite conflicts and aborts separately from unknown commit outcomes.
Persist or otherwise recover the outcome identity before losing the SQL
session that owns it. Never report a definite rollback or automatically rerun
SQL after possible submission. Automatic retries also need restrictions around
returned rows and side-effecting user functions.

### Savepoints and statement failure

Support both named savepoints and the internal statement savepoints used for
constraint failure. A failed statement must preserve earlier successful work
when SQLite requires it. `ABORT`, `FAIL`, `IGNORE`, `REPLACE`, and whole
transaction rollback have different effects.

A provisional design is a savepoint-aware mutation overlay above a retained
Mako read transaction. Rollback restores staged mutations and cursor state;
retaining extra read dependencies is conservative but may cause additional
conflicts. Validate this design against Mako's existing mutation and read paths
before adopting it. If participant changes are necessary, specify them at the
shared boundary. Do not implement rollback by committing compensating writes.
SQL-visible state such as schema caches and deferred foreign-key counters must
roll back with the storage effects.

### Records and ordered indexes

Use logical database and tree IDs rather than persistent SQLite page numbers.
Represent rowid tables as signed integer keys and SQLite-compatible record
payloads. Indexes and `WITHOUT ROWID` tables require ordered composite records.
Keep the logical layout versioned and separate from Mako's internal metadata.

The first comparison experiment must cover integer/real equivalence and order,
NULL, text and blobs, ascending/descending columns, composite prefixes, unique
constraints, and collations. SQLite record bytes are not an order-preserving
KV key encoding.

Prefer direct ordered KV records when a proven encoding preserves the required
comparison. Arbitrary collation callbacks may require an adapter-owned ordered
tree whose nodes are Mako KV objects and whose comparisons use Turso's SQL
comparison routines. Choose using correctness tests and measured operation
counts. A custom tree must reuse Mako transactions for node changes and remain
free of its own distributed commit or replication protocol. Reject unsupported
collations explicitly during a prototype; retain them as compatibility work.

Catalog, tree allocation, schema versions, rows, and index changes share the
transaction. Read schema versions as dependencies and invalidate stale prepared
statements. IDs need safe allocation and lifetime rules across drop/recreate,
rollback, migration, and recovery. SQL DDL should use logical namespaces inside
configured Mako tables rather than require dynamic column-family creation.
Range placement must avoid putting every SQL record on a single shard.

### Bounds and compatibility

The Rocks facade has no savepoint API. Direct RocksDB keys are limited to
1 MiB; optional Masstree retains its 1,024-byte native key limit. Values are
limited to 16 MiB and batches to 4,096 operations and 32 MiB. Historical
iterators page within their HLC boundary; ordinary scan collections remain
bounded. Durable prepare records have a separate encoded limit.
See the [current API contract](../mako-book.md#rust-rocksdb-compatibility).

SQL scans must page without silently ending at an API collection limit.
Large records, composite keys, and transactions need an explicit strategy.
Chunking a value cannot make a transaction exceed the durable prepare limit
safely. Prototypes may reject over-budget statements atomically; broader
compatibility requires qualified changes to the underlying limits or storage
protocol. Never split a SQL transaction into independently visible commits.

Maintain a compatibility inventory separating upstream Turso gaps, adapter
gaps, Mako resource limits, and deliberate distributed extensions. The inspected
Turso baseline has incomplete window functions, generated columns,
`WITHOUT ROWID`, and C APIs. [Pinned compatibility document][turso-compat].
Those remain work for this project; keeping them in an inventory does not make
them compatible.

Retain full SQLite SQL and application API compatibility as the destination.
Pin the SQLite version used as the differential oracle. Track storage-facing
APIs separately: backup/restore, incremental blobs, serialization, `VACUUM`,
integrity checks, `ATTACH`, pragmas, extensions, and application bindings.
Mako's native distributed data layout will differ from SQLite's file layout;
import/export must translate it if file interoperability is required by those
APIs. Never return successful no-ops for unsupported storage operations.

Raw Rocks API writes into SQL-owned catalog, row, or index namespaces can break
SQL constraints. Enforce namespace ownership in both API paths and test
rejection of unauthorized raw writes. Cross-API row interoperability
requires a documented encoding and invariant-preserving access API; it is not
implied by sharing a transaction runtime.

## Phases and exit checks

The phase order is deliberate. Resolve backend separation, read semantics,
and index comparison before broad feature work. Each phase can span several
small patches. A phase finishes only when its exit checks have recorded results.

### Phase 0 Baselines and dependency inventory

- Pin a reproducible Turso source revision and SQLite oracle. Check toolchain,
  Cargo feature, native dependency, and license requirements inside Docker.
  Keep the Mako Rust toolchain pin unless a specific incompatibility requires
  a separately recorded toolchain change.
- Record the unmodified Turso test baseline and the relevant Mako Rocks API
  and upper-layer baseline. Keep pre-existing failures distinct from regressions.
- Inventory durable storage access from Turso connection/database setup,
  cursor creation, execution, transaction completion, savepoints, catalog,
  recovery, and specialized index methods. Include paths outside `CursorTrait`.
- Choose a reproducible dependency mechanism: reachable pinned source plus
  tracked patches or pinned fork commits. Avoid floating `main` dependencies.

Exit: reproducible commands and source hashes, a storage call-site inventory,
an initial compatibility inventory, and a buildable dependency strategy.

### Phase 1 Separate Turso execution from persistent storage

- Add a backend contract for sessions, cursors, logical tree/catalog operations,
  and transaction lifecycle. Split pager-specific cursor methods from logical
  record operations rather than satisfy them with dummy pagers.
- Implement logical sessions for an instrumented model backend. Retain native
  WAL/MVCC state machines behind existing backend selection and shared cursor
  operations. Keep ordinary table/index opcodes and SQL compilation reusable.
  The [extraction audit](../testing/turso-sql/storage-boundary.md) records why
  native storage retains its existing implementation instead of a second
  adapter around its transaction state machines.
- Exercise create table, insert, indexed lookup, update, delete, commit, and
  rollback against the model. Route schema writes through the same backend.
- Inventory any remaining direct durable pager or MVCC calls. Keep temporary
  storage explicit and separate from persistent table selection.

Exit: ordinary SQL reaches the model backend, existing Turso backend tests
still pass, and no persistent user-data operation bypasses backend selection.
If the change spreads through the executor, revise this boundary before adding
Mako integration. A virtual table or VFS demonstration does not pass this phase.

Checkpoints:

- 1a complete: optional pager capability for logical cursors, with native core
  and SQL regressions passing. See [evidence](../testing/turso-sql/cursor-capability.md).
- 1b complete: backend-owned sessions, catalog metadata and transaction
  lifecycle route ordinary table/index SQL to an instrumented model backend.
  See [evidence](../testing/turso-sql/logical-backend.md).
- 1c complete: named savepoints, shared reader lifetime and
  cancellation, with model regressions for schema/counter restoration and
  resumed operations. See [evidence](../testing/turso-sql/logical-lifecycle.md).
- 1d complete: audit and close unmapped persistent dispatch paths,
  including attachment, maintenance and extension entry points. Retain native
  dispatch with its existing state machines. See the
  [extraction audit](../testing/turso-sql/storage-boundary.md).

### Phase 2 Shared Mako client contract and SQL transaction semantics

- Extract the reusable Rocks session adapter with unchanged existing behavior.
  Keep its model tests independent of physical engines and Turso.
- Resolve and test the read-consistency model, including results observable
  before commit, absence reads, phantoms, and reads across participants.
- Add bounded cursor continuation, savepoint effects, cancellation, and outcome
  resolution. Preserve worker affinity and migration routing protection.
- Define SQL error/state transitions and explicit transaction modes. Audit the
  transport needed by external SQL processes; reuse the distributed coordinator
  rather than the auto-commit gateway or a second transaction implementation.
- Update core proofs and negative controls if a transaction invariant changes.

Exit: shared contract tests, existing Rocks API tests, and affected protocol
checks pass. Model histories cover savepoint rollback, paged reads, uncertain
commit, dropped sessions, and resumed I/O without duplicate effects. Any new
core guarantee also needs real-adapter qualification, not only a model result.

Phase 2 checkpoints:

- 2a passed: generic transaction identity, outcomes, errors, sessions and affine
  coordinator ownership now live in `mako-kv`. Column-family and Rocks
  write-option adaptation remain in `mako-rocksdb`, with its existing adapter
  entry point preserved. The [type/session checkpoint](../testing/turso-sql/mako-kv-types.md)
  and [runtime checkpoint](../testing/turso-sql/mako-kv-runtime.md) passed model,
  concrete Rocks/Masstree, production dependency/symbol and bounded upper gates.
- 2b in progress: the [concrete read histories](../testing/turso-sql/read-histories.md)
  reproduce mixed point, absence and empty-range observations across participants
  before commit rejects the attempt. Local Rocks scan pages retain their local
  snapshot. The [pinned SQLite oracle comparison](../testing/turso-sql/read-view.md)
  also proves that incremental validation alone misses fixed-snapshot timing:
  a later participant can advance the view without invalidating earlier reads.
  The [capture/check model](../testing/turso-sql/read-view-model.md) now passes
  exhaustive histories, formal proof and semantic negative controls. Rocks now
  implements retained capture/check with native metadata-race and storage
  conformance tests. The distributed path now captures all configured owners,
  keeps idle views alive and completes read-only views through saved decisions.
  Two-shard native histories pass, including stale upgrades and lost commit
  replies. Native schedules now also cover partial installation, participant
  restart, remote Raft leader loss and migration with an open view. Runtime,
  engine regression and production binary gates passed; the failure-schedule
  checkpoint passed all 78 bounded upper stages in 203.938 seconds. Masstree support followed in the
  retained-view and writer-counter checkpoints recorded below. Initial phase 2c
  work used the qualified Rocks path, preserving the engine order in phase 4.
  Do not expose SQL rows on commit-time certification alone.
- 2c passed on Rocks: savepoint-aware staged effects now pass ten model cases,
  including 16,807 short histories, and three native two-shard histories.
  See the [staged session checkpoint](../testing/turso-sql/staged-sessions.md).
  Its bounded upper gate passed all 79 stages in 202.800 seconds. The cursor
  follow-up now passes thirteen model cases and all twenty native KV histories,
  including active-reader lease maintenance and maximum-key scan requests.
  That follow-up passed all 79 upper stages in 210.467 seconds. The
  [queued command checkpoint](../testing/turso-sql/queued-sessions.md) now passes
  twenty shared-session model cases and three new native cases. Its bounded
  gate passed all 79 stages in 202.980 seconds. The
  [saved-abort cleanup checkpoint](../testing/turso-sql/unprepared-cleanup.md)
  now qualifies lost participant leases, pending pin release, delayed execution,
  coordinator restart and lost registration replies. Its final bounded gate
  passed all 79 stages in 205.076 seconds. The
  [automatic cleanup checkpoint](../testing/turso-sql/cleanup-worker.md) now
  passes all 28 KV histories, 30 Rocks API integration cases, six optional
  Masstree regressions and the production executable audit. Its bounded gate
  passed all 79 stages in 207.817 seconds. SQL transaction-state mapping follows.
- 2d in progress: the [first frontend checkpoint](../testing/turso-sql/transaction-state.md)
  adds SQLite transaction-state oracles and logical commit with retained readers.
  It covers writer visibility, explicit COMMIT with open readers, lazy pre-read
  savepoints and readers closing during pending commit. The
  [cleanup and schema follow-up](../testing/turso-sql/state-cleanup.md) preserves
  readers on failed or abandoned writes and defers savepoint materialization
  through schema preparation. The [reprepare follow-up](../testing/turso-sql/reprepare.md)
  keeps an older statement within its sibling's active snapshot. The
  [cleanup error follow-up](../testing/turso-sql/cleanup-errors.md) preserves both
  the operation error and a failed cleanup. The
  [native ownership checkpoint](../testing/turso-sql/owned-read-view.md) adds
  bounded Rocks snapshot exports independent of transaction/worker lifetimes.
  It passed 32 storage tests, four adapter histories, 28 KV histories, 30 Rocks
  API cases and all 79 upper stages in 206.895 seconds. The
  [read-lease contract](../testing/turso-sql/read-lease.md) passed all 88 upper
  stages in 221.594 seconds, including 196 protocol scenarios and 61 proof
  obligations. The [shard read-handle integration](../testing/turso-sql/read-view-rpc.md)
  passed four native cases, 28 KV histories, 30 Rocks API cases, six optional
  Masstree regressions and all 88 upper stages in 225.449 seconds, including
  199 protocol scenarios. The [client ownership checkpoint](../testing/turso-sql/read-client.md)
  passed 36 KV histories, 30 Rocks API cases, six optional Masstree regressions
  and all 89 upper stages in 222.163 seconds. It includes eight new durable
  two-shard histories and a known-commit/read-failure case.
  [Staged/queued retention](../testing/turso-sql/staged-retention.md) passed 28
  model cases, 12 relevant durable two-shard histories, three shared Rocks/KV
  cases and all 89 upper stages in 213.217 seconds.
  [Private write admission](../testing/turso-sql/staged-admission.md) preserves
  concurrent disjoint staged writers through flush, while OCC still rejects
  point and range conflicts. All 46 KV histories, three shared Rocks/KV cases
  and 89 upper stages passed. The successor checkpoint below adds later write upgrades.
  Distributed retained-view completion, transaction
  modes, cursor invalidation and full outcome mapping remain open.
  [Sequential SQLite comparisons](../testing/turso-sql/sql-differential.md) now
  cover statement conflict policies, deferred foreign keys, trigger rollback,
  AUTOINCREMENT and atomic record-limit rejection on native Mako. The
  [schema rollback checkpoint](../testing/turso-sql/schema-rollback.md) now
  invalidates persistent cursors after DDL rollback, preserves local sort
  results, and retains read cursors through row-only rollback.
  [Unfinished-writer rollback](../testing/turso-sql/writer-rollback.md) now
  preserves buffered RETURNING rows, aborts suspended writes and discards
  obsolete statement marks. [Interrupt histories](../testing/turso-sql/interrupt.md)
  now distinguish read and write cancellation, preserve cleanup failures and
  retain pending commit outcomes.
  [Successor writers](../testing/turso-sql/successor-writers.md) now preserve SQL
  cursors across completed transactions and later writes, reject stale views,
  and keep new outcome identities. Strong transaction modes follow.

#### Completed-reader write upgrades

[Physical publication accounting](../testing/turso-sql/publication-count.md)
counts each newly published row version. [Completed-export facts](../testing/turso-sql/successor-facts.md)
bind the confirmed source outcome to its own publication count and check every
original owner. The verified relation rejects foreign publications and overflow;
lost authority fails the export.

[Successor writers](../testing/turso-sql/successor-writers.md) now capture and
admit a new transaction through shared KV, then validate the old exports again
before returning it. SQL replaces its source only after admission and savepoint
setup succeed. The new transaction owns allocations and uncertain outcomes.
Old bounded KV continuations cannot move into it, while SQL cursor positions
continue according to the pinned SQLite lifecycle histories.

Focused model and durable two-owner histories cover commit, abort, no-op writes,
foreign changes, capture/admission races, pending writers, unknown outcomes,
owner loss and repeated successors. Existing concurrent writers remain enabled.
The SQL cases also cover savepoint rebinding, sorted results, schema rollback
and resolution without replay. Explicit reservation modes are covered below.

#### Reserved transaction modes

The [bounded reservation contract](../testing/turso-sql/writer-reservation-contract.md)
now passes 12 decision/registry tests, 15 proof obligations and seven semantic
negative controls. The full upper gate passes 101 stages. It specifies shared
and reserved claims, prefix overlap, exact origins, frozen prepare/uncertainty,
partial acquisition and recovery.

[Durable claim metadata](../testing/turso-sql/writer-journal.md) now persists one
claim with prepared redo. Old record and checkpoint encodings remain readable;
older readers reject the new tags. Bounded format tests, Rocks checkpoint/reopen
histories, MemoryLog/LocalLog/Raft contracts and the existing native SQL/KV gates
pass.

[Native participant ownership](../testing/turso-sql/native-writer-claims.md)
now binds claims to every captured owner, renews them with participant progress,
freezes before prepare, restores before admission and releases after confirmed
physical completion. Native contention and capacity preserve the original
reader; uncertain cleanup keeps the original identity. The final runtime run
passes 66 tests and the upper gate passes 102 stages. Existing Rocks, KV, SQL,
CLI and recovery regressions pass. Public KV modes and SQL syntax remain pending.

[Late admission replies](../testing/turso-sql/writer-admission-time.md) now have
an elapsed-time check. A history that expires both original participants and
admits a competing writer rejects the delayed old response. All 67 native
tests and the complete upper gate pass for that correction.

[Scoped public KV admission](../testing/turso-sql/kv-scopes.md) now checks immutable
table/prefix ownership before private overlay access and native I/O. Direct SQL
reads capture their view before data access; direct mutations acquire claims,
including absent deletes. Staging preserves typed refusals and Reserved ownership
through savepoint rollback. Mode-aware successors acquire their final mode before
exposure. Legacy whole-table SQL sessions take overlapping claims. Ordinary
writers retain concurrent OCC behavior.

The [bounded promotion contract](../testing/turso-sql/writer-promotion-contract.md)
now supports provisional strengthening, exact-token confirmation and reversal
that restores Shared ownership. Each new promotion replaces the claim serial;
old confirmation or reversal tokens cannot affect a later attempt. Provisional
claims cannot prepare or be restored as final durable ownership. Eight registry
histories, exhaustive decision checks, three semantic negative controls and the
complete 106-stage upper gate pass.

The [native and public KV binding](../testing/turso-sql/native-promotion.md) now
promotes the original captured participants, reverts partial acquisition before
returning typed refusal, and confirms every owner before exposing Reserved.
Participants retain replacement IDs before replies, and unknown promotion or
cleanup keeps the original attempt's resolution identity. Private writes and
savepoints survive refusal; savepoint undo retains a successful reservation.
Pending promotion cannot mutate or lock. The delayed final-confirmation history
also enforces the existing lease budget. All 80 native runtime/claim tests,
24 recovery tests and the complete upper gate pass. The full KV, Rocks, SQL,
SQLite differential and CLI regressions pass as recorded in that checkpoint.

The [SQL IMMEDIATE binding](../testing/turso-sql/immediate.md) now carries explicit
reservation intent through Turso and scopes all adapter transactions to their
catalog namespace. A fresh failed BEGIN cleans up its candidate; refusal over
an existing reader keeps the old view and distinguishes BUSY from BUSY_SNAPSHOT.
Ordinary writers retain concurrent OCC behavior. The callback is synchronous,
matching the current KV client, so a suspended BEGIN cannot strand an accepted
promotion.

The native lifecycle histories match the pinned SQLite 3.50.4 oracle. BEGIN
IMMEDIATE over an unfinished autocommit INSERT RETURNING preserves its writer.
Nested BEGIN acquires ownership before reporting the nesting error, and
contention takes precedence over that error. The same prepared fresh BEGIN can
retry after BUSY without reset. Further cases cover savepoint undo, zero-row
writes, retained-source successors, namespace isolation, dropped connections
and uncertain completion. The checkpoint also fixes the numeric extended
BUSY_SNAPSHOT code to 517.

Reservations now use the original transaction, participant lease, captured owners
and authority epoch. Prepare retains the final mode durably; a known terminal
releases it only after required physical acknowledgements. Unknown completion
keeps it fenced for exact-ID resolution. Lease expiry, restart, migration and
leader changes must not admit a conflicting writer while an older prepared
transaction can still publish.

The [WAL-compatible logical policy](../testing/turso-sql/wal-policy.md) now
reports `wal` and implements EXCLUSIVE using the same scoped writer reservation
as IMMEDIATE. Journal queries and idempotent requests preserve transaction state.
Native pager controls that do not configure Mako now fail explicitly. Mako owns
durability; the SQL policy introduces no SQLite WAL or page storage.

The [reader-exclusion contract](../testing/turso-sql/reader-exclusion-contract.md)
adds bounded scoped readers and Pending/Granted gates. Existing readers finish
while pending exclusion blocks new ones; exact completed-source capabilities
support retained readers. Recovery restores exclusion before reopening admission
and waits for older reader holders to drain. The
[native scoped-reader binding](../testing/turso-sql/scoped-readers.md) now owns
those claims through participant capture, exported views and in-flight users.
Public SQL KV capture sends the fixed scope to every original owner. Native
access checks enforce it. Lost replies and unknown cleanup keep the original
transaction identity, and borrowed exports hold recovery closed until they finish.
The [durable exclusion binding](../testing/turso-sql/durable-exclusion.md) now
persists granted exclusion with Reserved ownership and redo. Recovery restores
both before admission opens, and only confirmed physical completion releases
them. Format, native, recovery, public KV, Rocks, SQL, CLI and upper qualification
pass. The [production request binding](../testing/turso-sql/exclusion-requests.md)
now implements all-owner requests and exact completed-source transfer. Full
qualification passes 111 native, 24 recovery, 69 public KV, 32 Rocks and 49 SQL
histories, six SQLite differential cases and the CLI suites. Its upper gate passes
114 stages in 241.496 seconds, with 271 protocol, 59 workspace and 30 sharding
tests. All 5373 frozen source inputs still match.
The [logical pre-commit callback](../testing/turso-sql/precommit.md) now preserves
explicit transactions and savepoints on BUSY, rolls back automatic writes after
the busy handler declines, and resumes pending commit I/O without readmission.
All 54 model tests, 1870 core tests and 23360 SQL corpus cases pass, along with
native SQL, differential, linked KV and CLI qualification. The
[persisted rollback policy](../testing/turso-sql/rollback-policy.md) now binds this
callback and EXCLUSIVE to native reader exclusion. Its 12 focused native
histories, pinned SQLite oracle and CLI creation/reopen history pass. Full
qualification passes 22 storage tests, 61 native SQL histories, six SQLite
differential cases, 69 linked KV histories and the CLI suites. All 5386 frozen
inputs match; unchanged runtime and upper-gate inputs retain their prior results.

Mainline `2991e626d82d9723db8754462be891f95d588bc7` is merged after that
checkpoint. The SQL workspace now also selects its patched RocksDB 0.25.0
wrapper. Locked Linux dependency metadata confirms the local wrapper and the
unchanged registry `librocksdb-sys` 0.19.0+11.8.1. All 17 byte-store tests pass,
including repeated invalid column-family listings. The metadata and test logs
are `logs/sql-rocks-listing-merge-metadata-02.{json,log}` and
`logs/sql-rocks-listing-merge-store-01.log` under `/var/tmp/mako-turso-sql-build`.

Rollback policy can now be selected when a database is created. The pinned SQLite probe distinguishes
a fresh failed EXCLUSIVE, an established reader that keeps Pending after BUSY,
and an existing writer that does not strengthen its reader lock. Explicit COMMIT
BUSY retains the writer, while autocommit RETURNING completion BUSY rolls back
the statement and permits a caller-driven restart. The frontend now supplies
those commit-admission lifetimes. The adapter persists the database's policy and
binds native exclusion to SQL write state. Existing readers
that retain Pending across read-only completion need to keep their candidate
until the last reader closes. Mode changes also need distributed connection
ownership because SQLite can refuse leaving WAL while idle WAL peers remain
open. [Connection-local rollback variants](../testing/turso-sql/rollback-variants.md)
now support PERSIST and TRUNCATE with SQLite's modified-transaction behavior.
Full qualification passes 23 storage tests, 66 SQL histories, six SQLite
comparisons, 69 linked KV histories and the CLI suites. All 5394 frozen inputs
match. The subsequent [MEMORY checkpoint](../testing/turso-sql/memory-policy.md)
adds the connection-local MEMORY setting with the same rollback/exclusion rules.
Both engines pass 68 SQL histories, six SQLite comparisons and CLI qualification.
The [connection membership checkpoint](../testing/turso-sql/connection-leases.md)
exports a finite, maintained lease from the original scoped transaction.
After known completion it retains no data snapshot, epoch pin, worker lane or
active log permit. The [connection-exclusion checkpoint](../testing/turso-sql/connection-exclusion.md)
binds original sources to durable prepare and recovery. The
[runtime transition checkpoint](../testing/turso-sql/journal-transitions.md)
then connects that ownership to Turso's journal callback and schema probes.
Both engines pass all 92 native SQL histories, six differential cases and the
CLI suites; the pinned oracle asserts 96 transition histories. Cached mode,
durable policy and WAL membership have separate lifetimes. The
[journal-options checkpoint](../testing/turso-sql/journal-options.md) adds OFF,
case-insensitive prefixes, empty strings and numeric requests. Both engines
pass 100 SQL histories, six differential cases and the CLI suites. Its SQLite
oracle asserts 215 histories. OFF retains Mako's durable transaction contract;
SQLite's undefined OFF rollback paths have separate Mako atomicity tests.
The same checkpoint fixes per-transaction thread creation in shared KV after
a long-lived SQL database exhausted Masstree thread registrations. Persistent
coordinator threads preserve per-attempt native cleanup and saved outcome
identity. Both engines pass 85 KV histories in each dependency graph, and all
65 Rocks API cases pass. Distributed frontend recovery and original-outcome
resolution are next.
See [SQLite transaction modes](https://www.sqlite.org/lang_transaction.html#deferred_immediate_and_exclusive_transactions).

### Phase 3 SQL catalog records and indexes

Implementation uses comparison-aware logical B-trees over transactional KV
objects. A node stores short inline ordering keys or references to long keys;
record values live separately. SQL comparison remains in Turso, so physical
byte-key order does not substitute for SQLite collations. Tree generations make
clear/drop publication atomic and permit bounded later reclamation. No SQLite
page format, VFS or Turso WAL participates in durable SQL storage.

The [first storage checkpoint](../testing/turso-sql/logical-trees.md) implements
the generic tree/catalog algorithms and failure rollback. All 16 storage tests,
strict Clippy and 89 upper stages passed. The native integration below connects
these algorithms to Mako sessions and Turso records.

The [first native SQL adapter](../testing/turso-sql/native-sql.md) now runs in the
separate `sql` workspace. Ten SQL histories plus the child entry point pass over
durable Rocks participants, including concurrent disjoint writers, retained
readers, lost replies and SQLite ordering comparisons. Native integration also
found and fixed explicit read-only rollback releasing a surviving cursor.
The [ownership and restart checkpoint](../testing/turso-sql/sql-ownership.md)
adds explicit SQL table admission, raw API isolation, distinct logical namespaces
and native engine reopen. The [schema/index histories](../testing/turso-sql/schema-races.md)
cover competing unique inserts and catalog creation, schema reprepare, active
readers across drop/recreate and failed unique-index creation. Full lifecycle
mapping, broader SQL coverage, crash recovery and failover remain open before
these phases can close.

- Implement logical databases/trees, record storage, catalog metadata, schema
  versions, rowid allocation, and index cursor semantics.
- Select the comparison strategy with differential tests against SQLite and
  Turso. Test custom collations or retain an explicit failing compatibility case
  until their comparison-aware path is implemented.
- Make index creation, updates, uniqueness checks, and catalog publication
  atomic. Test unique-key races and concurrent schema changes.
- Specify safe reclamation after drop, large record handling, key limits, and
  scan paging. Keep SQL-owned namespaces inaccessible to ordinary raw writes.

Exit: model-backed SQL tests cover schema rollback, secondary indexes,
read-your-writes, forward/reverse seeks, cursor restoration, ordering, and
budget failures with no partially published rows or catalog.

### Phase 4 Single shard end-to-end integration

- Connect the Turso backend to a real Mako runtime with synchronous LocalLog
  and direct RocksDB storage first. Add optional Masstree through the same API.
- Provide a minimal Rust SQL connection API and `mako_sql` shell as a leaf
  consumer. Support prepared statements, bindings, rows, explicit transactions,
  and clear error/outcome reporting.
- Test close/reopen, statement reset/drop, savepoints, constraints, triggers,
  schema changes, and multiple connections against the SQLite oracle.
- Run simultaneous independent writers and verify there is no implicit
  database-wide writer lock in normal transaction mode.

The [embedded SQL command](../testing/turso-sql/sql-cli.md) now accepts batches
or streamed input and resolves saved outcomes through the same runtime. Its
process histories cover forced exit before/after commit, explicit rollback on
EOF, lost replies and catalog recovery. The later
[SQL replica checkpoint](../testing/turso-sql/replication.md) adds leader loss,
lost commit replies and an isolated frontend using three replica processes.
Multi-owner crash and migration qualification remain open.

Exit: durable SQL data and schema recover entirely from Mako; no Turso user
database or WAL file is authoritative. Real-backend SQL tests pass in both
storage configurations, and existing Rocks callers retain their behavior.

The combined WITHOUT ROWID qualification covers secondary-index, UPSERT,
REPLACE and foreign-key patches after the UPDATE checkpoint. Each patch keeps its isolated
frontend source identity and regression evidence. One final combined source
must pass both Mako engines' complete adapter and recovery suites, the expanded
SQL selection, runner checks and dependency checks. Report these as combined
backend results; do not attribute them to an earlier standalone source tree.
This avoids repeating the same long backend baseline after every frontend patch.

### Phase 5 Distributed SQL and recovery

The [SQL replica checkpoint](../testing/turso-sql/replication.md) passes on both
engines. Acknowledged rows/indexes/catalog survive leader loss; private joined
header/data/schema effects disappear. Lost replies resolve the original ID
after failover without replay. An isolated idle WAL connection returns no rows
and retains its original fence after observing the new term. This covers three
replicas of one logical owner. The
[multi-owner checkpoint](../testing/turso-sql/distributed.md) then qualifies
row/index/catalog transactions, complete scans through split index nodes,
retained cursors and admitted writers during range freeze, and original lost
commit resolution on both engines. It uses two data owners and two SQL
processors. The [constraint-code fix](../testing/turso-sql/constraint-codes.md)
now preserves typed SQLite errors at the Rust/CLI boundary. The
[prepared recovery checkpoint](../testing/turso-sql/prepared-recovery.md)
qualifies a coordinator crash after durable Commit with one participant
installed and another prepared. It also fixes stale transaction routing on
cold restart after a completed move. Prepared participant loss, interrupted
SQL migration and active cursor failure histories remain open.

- Run SQL transactions across shards and SQL processors across processes.
  Verify indexed scans cross range boundaries in both directions.
- Exercise Raft replication, leader changes, coordinator/participant crashes,
  migration, and shard/replica administration during transactions and scans.
- Inject failures before prepare, after durable decision, during participant
  application, and after commit but before the SQL response. Reconnect and
  resolve the original identity.
- Cover transactions spanning SQL tables, indexes, schema changes, and attached
  logical databases. Reject unsupported external attachments before effects.

Exit: transaction histories and logical invariant checks show no partial row,
index, or catalog commits; no duplicate execution after lost replies; and no
stale or incomplete results silently accepted during migration. Restart and
failover retain acknowledged commits under the configured durability contract.

### Phase 6 SQLite compatibility closure

The combined [TEMP and stored-schema checkpoint](../testing/turso-sql/temp-and-schema-text.md)
now includes frontend patches 35 through 46, Mako format-3 page-size metadata,
and SQLite-compatible ALTER text. The applied frontend passes 168 logical
models, 1,874 core tests, 24,150 native SQL cases and 644 PostgreSQL cases.
The native SQL run retains 873 declared skips. These frontend results do not
qualify Mako storage.

Both engines passed the complete root41 adapter gate. The first combined run
after page-size integration exposed an existing connection-opening regression.
Its unchanged assertion now passes with a shared-KV certified metadata read.
That read completes ordinary OCC/2PC before publishing the opening header,
without acquiring SQL reader admission. The replacement root43 gate passed
177 native and eight replication histories on RocksDB, then exposed a test
helper that unwrapped an uncertain connection-open result. The helper now
reports that result and resolves its original metadata transaction before
opening a fresh connection. Both recovery histories pass on both engines.

Frontend44 fixes cached page-size preparation and reprepare during reader
exclusion. It is qualified in an isolated checkout with 165 logical models,
1,874 core tests, 24,110 native SQL cases and 644 PostgreSQL cases.
Frontend45 is qualified at `ecdd1c770` and preserves declared
catalog-object spelling in schema rows and metadata pragmas. It passes 166
logical models, 1,874 core tests, 24,142 native SQL cases with 873 skips, 644
PostgreSQL cases and four index mutation instruction comparisons. Its 32 new
SQLite controls cover stored names, metadata and rename undo. Frontend46 uses
the last requested page size when creating TEMP, with 4096 as the absent or
invalid-hint default. Its eight SQL controls and two logical models pass after
observed failures. All three patches are now applied to Mako.

The completed candidate has 273 frozen inputs and passes 179 native, eight
replication, eight distributed, 36 differential, 89 KV and 2,771 selected SQL
passes per engine, plus strict Clippy. The 12 affected native histories, two
opening-recovery histories and 40 new SQL controls pass on both engines.
Focused corpus verification found
one outdated TEMP page-size expectation in the fixture importer; pinned SQLite
confirms the correction. The combined gate passed 179 native, eight replication,
eight distributed and 36 differential histories on RocksDB, then found a queued
KV test that unwrapped a documented transient Busy during original-ID resolution.
The test now retries only Busy within a fixed deadline and keeps its later-write
assertions. All 89 RocksDB KV histories pass on inputs09. Strict Clippy then
identified three needless test borrows. Inputs10 remove those borrows without
changing SQL or assertions; all three affected histories and strict Clippy pass
on both engines. `sql-catalog-page-rocksdb-adapter-qualified-01.json` records the
RocksDB adapter result and its test-only validation inheritance. The selected
RocksDB corpus passes all 2,771 cases, with one existing custom-types extension
skip. `sql-catalog-page-rocksdb-qualified-01.json` binds those results. The full
Masstree adapter passed 179 native, eight replication and eight distributed
histories, then a 728-statement trigger-policy differential matrix hit the
runner's 180-second limit after 637 comparisons. The identical binary passed
all statements in 78.5 seconds on rerun. Inputs11 adds the CI and runner files
to the 271 earlier frozen inputs and sets the differential deadline to the
native suite's 600 seconds. Every production file and assertion is unchanged.
All 36 Masstree differential cases, 89 KV histories and strict Clippy now pass.
`sql-catalog-page-masstree-adapter-qualified-01.json` binds the completed adapter
gate. Its 2,771 selected SQL cases also pass, with the same existing custom-types
extension skip. `sql-temp-schema-qualified-01.json` binds the completed
two-engine TEMP/schema/page-size checkpoint. This selected gate does not
complete full SQLite compatibility.
Mainline `8fbd65013` remains included; fetch and no-op merge16 verified all
273 frozen root inputs at the alias-view checkpoint.

Persistent ATTACH requires multiple exact catalog scopes under one transaction.
An isolated shared-KV contract draft passes 139 protocol, six KV unit and 47
staged-session tests plus strict Clippy. It covers independent prefix bounds,
shared savepoint undo, uncertain completion identity and immutable scope capture.
The isolated journal extension passes 193 protocol checks and strict Clippy.
It saves each catalog's writer mode and exclusion flags with one immutable
prepare. Runtime recovery now owns the complete claim collection through physical
completion. All 137 runtime library tests pass on RocksDB. The four new restart
histories pass on both engines, with strict Clippy. Isolated commit `90f3fddd3`
records the scope, journal and recovery work. These changes are not yet integrated
into the feature worktree. The next isolated reader draft passes 188 protocol
checks and seven native histories on each engine, with strict Clippy. It captures
one certified view for a bounded catalog set, preserves exact authorization in
retained readers and connection memberships, and cleans partial capture under
the original transaction ID. All 144 RocksDB runtime regressions pass. Isolated
commit `93ff7924c` records the reader changes, with qualification bound to 38
inputs in `sql-catalog-readers-qualified-01.json`.
The next isolated writer draft adds canonical catalog modes and one acquisition
and promotion operation across all original owners. It defers confirmation until
every catalog grants admission, and preserves prior modes on refusal. Its 209
protocol checks and strict Clippy pass. Twelve native histories pass on each
engine, along with all 156 RocksDB runtime regressions. Isolated commit
`6731b2a00` records the writer checkpoint, qualified in
`sql-catalog-writers-qualified-01.json`. The shared-KV bridge now passes six
unit and 52 staged-model cases plus strict Clippy. Six new native histories
pass on each engine, and all 92 isolated RocksDB KV histories pass. Isolated commit
`9b5efafa9` records the bridge. Qualification is bound to 53 inputs in
`sql-catalog-kv-qualified-01.json`. The isolated base
has 86 previous histories and six new ones; root's three metadata histories
remain separate until integration.
The isolated live-authorization extension now passes 181 protocol checks and
strict Clippy. It prepares additions on every owner before confirming them,
retains old exported scope generations, and cancels only additions on refusal.
Eleven native histories now pass on each engine, and all 167 RocksDB runtime
regressions pass. A Masstree fixture initially used two native workers on one
thread; inputs02 moves publication to another thread and uses native actors for
held foreign gates. All 92 KV regressions pass against those frozen
inputs. Commit `07d0c7ada` records this native checkpoint, with 58 inputs bound
in `sql-catalog-extension-qualified-01.json`. The shared-KV extension candidate in a separate checkout passes six unit
and 57 staged-model cases, strict engine-free Clippy, and compilation with both
engine configurations. It preserves private rows, savepoints and cursor identity,
checks exact provider ownership after admission or refusal, and invalidates every
old/new export after uncertain completion. All five new native histories pass on both engines, with strict Clippy;
all 97 KV regressions pass with separate binaries and ports 21000..22000.
Commit `389206d88` records this bridge, qualified on 60 inputs in
`sql-catalog-extension-kv-qualified-01.json`. Its first native Clippy pass required
`inspect_err` for an error-side effect; the preserved correction changes no
behavior. SQL catalog routing and per-alias views still need implementation.
Commit `adefd0bf7` adds independent physical view capture without opening another
transaction or replacing an active participant. Seven RocksDB view cases, four
Masstree view cases, five RocksDB adapter cases and three Masstree adapter cases
pass, with strict Clippy for all five involved packages. The composed storage,
runtime and KV candidate also compiles with both engine configurations.
`sql-independent-views-qualified-01.json` binds this component checkpoint.
Commit `68a7dfbbf` records distributed alias views in the isolated chain, now
also retained by `feature/turso-catalog-contracts`. Qualification is bound to 75
inputs in `sql-catalog-views-qualified-01.json`: 183 protocol checks, 15 native
histories on each engine, 181 runtime regressions plus the added interleaving
control, 97 KV histories and strict runtime/KV Clippy. Captures retain distinct
bases under one original transaction ID and validate every owner before
exposure. Healthy refusal preserves older views; lost replies require cleanup
under the original ID. The extra control publishes across both owners between
their captures and requires rejection of the mixed cut. It passes on both
engines. Component accounting is 172,698 Source and 359,815 Total LOC.
Alias writes remain refused until catalog-local writer adoption and phantom
checks exist. Shared-KV alias visibility and SQL ATTACH routing remain pending.
The TEMP/schema checkpoint is committed at `8136a67d9`. Merge `224e2e862` brings
the catalog chain through `17a855119` into the root worktree; its full adapter gates pass
on both engines and 350 frozen inputs. The merge preserves certified metadata reads and
multi-catalog begin. Compilation caught one remaining scalar scope in metadata
bootstrap; it now converts to an exact singleton. Inputs02 records that fix and
the failed inputs01 build. `sql-catalog-composition-qualified-01.json` records
179 native, eight replication, eight distributed, 36 differential and 100 KV
cases per engine, plus strict Clippy.
Mainline fetch and no-op merge17 still include `8fbd65013`.

Three further storage contracts now have component evidence. Commit `17a855119`
adds bounded catalog publication facts, including writers that predate capture.
Its 162 protocol-enabled core cases, 133 default cases and 114 local-only cases
pass, with strict Clippy and 216,216 modeled interleavings. Commit `49c608181`
adds allocation-free publication from an existing atomic batch plan and explicit
ownership through native lock cleanup. Its 171 protocol-enabled and 142 default
cases pass, including the 100,000-row batch limit, with strict Clippy.
Commit `7b5823dcf` connects the counters to Masstree row guards and protocol
tickets. All 63 component and 31 wrapper cases pass, including nine new catalog
controls, with strict Clippy. Native installation errors and poisoned directory
insertion fence old markers even if later unlocking succeeds. These last two
commits remain separate from the running root composition gate.
Commit `191825790` adds RocksDB catalog tracking to both native application paths.
It borrows the existing publication plan, retains exact row-writer ownership
through lock release, and invalidates old markers after checkpoint replacement.
All 55 RocksDB component cases pass, including nine new catalog controls.
The 15 distributed alias-view histories pass on each engine with both native
publication implementations, with strict runtime Clippy. Default and test-hook
RocksDB Clippy also pass after gating a test-only import. The import-only change
is recorded explicitly in inputs02; it changes no executable code or assertion.
`sql-rocks-catalog-qualified-01.json` and
`sql-catalog-publication-runtime-qualified-01.json` bind those results to 30 and
130 inputs respectively. This commit remains separate from the root composition.
Commit `d03b9eb11` binds catalog markers to bounded physical views on both engines.
The marker precedes physical capture; reads retain immutable data after later
publication, enforce table/prefix bounds, and reject lost lifetime or epoch.
`sql-bounded-catalog-qualified-01.json` binds 194 inputs and native archives to
144 default and 173 protocol core tests, 60 RocksDB, 63 Masstree and 37 wrapper
cases, with strict Clippy. Thirteen new cases cover range authority, retained
bases, private writes, capacity cleanup, pending installation and replacement.
Commit `63dda4459` routes runtime aliases through the bounded storage interface.
Both engine profiles pass all 183 runtime regressions, including 16 alias-view
histories. The seven RocksDB and five Masstree adapter cases, storage model and
strict Clippy also pass. `sql-bounded-catalog-runtime-qualified-01.json` binds
344 inputs and test binaries. Shared-KV visibility, exports and SQL routing
remain required.
Mainline fetch18 and an isolated no-op merge still find `8fbd65013` included in
both checkouts. All 350 root and 130 isolated frozen input hashes match.
Fetch19 and another isolated no-op merge still find that mainline included;
all 350 root and 194 bounded-native-view hashes match. The root RocksDB merge
gate passes 179 native, eight replication, eight distributed, 36 differential
and 100 KV cases plus strict Clippy. The Masstree gate now passes the same suites.
Fetch20 and another isolated no-op merge still include `8fbd65013`; all 350 root
and 196 current native input hashes match.
Eight more pinned SQLite writer-adoption histories bring the reference set to
24. They require one writer alias per physical catalog, preserve an old WAL
alias while a fresh alias commits, preserve the transaction after stale-alias
write refusal, and retain alias snapshots across ROLLBACK TO. These are reference
observations, not Mako compatibility results.
SQLite's late auxiliary-database reads also require a separate snapshot decision:
extending authorization on an older global view does not match the pinned
reference histories. Those cases remain required.
Commit `50373f424` adds native RocksDB alias observations and local writer
adoption in the original STO frame. Its 81 component tests include 21 new
histories, with strict Clippy under both feature profiles. Scoped predicates
share the original physical scanner lock, and ordinary KV dependencies remain
required. The [alias checkpoint](../testing/turso-sql/catalog-aliases.md) records
the contracts and limits. Distributed writer adoption, shared-KV visibility
and SQL ATTACH routing remain required.
Commit `789d63674` records native writer ownership in catalog publication facts.
Its gate passes 148 default and 177 protocol core tests, 81 RocksDB, 66 Masstree
and 37 wrapper cases, with strict Clippy. Four core and three native cases are
new. `sql-catalog-owner-qualified-01.json` binds 196 inputs and native artifacts.
This supplies the native owner facts used by Masstree alias scan validation.
The distributed writer certificate still needs implementation.
The root now includes the remaining catalog chain through `789d63674`. Only
generated accounting files conflicted; those were regenerated. All 196 native
input hashes match the qualified source. The 326 runtime build inputs match the
isolated checkout. The merge gate freezes 612 inputs and checks the 16 runtime
alias histories plus eight SQL snapshot, concurrency, rollback and restart
histories on each engine, with strict SQL Clippy. All pass, as recorded in
`sql-catalog-native-merge-qualified-01.json`. The prior full SQL gate remains
bound to `224e2e862`; it is not claimed as a rerun of the newer composition.
Masstree alias operations now pass 69 native and 61 wrapper tests, strict
Clippy and four ownership doctests. The 27 new histories preserve canonical
native Row intents and locks, old/fresh alias independence, scoped scan
predicates, private values, original dependencies and redo/recovery. The
capacity case found and now checks immediate pin release on completion.
`sql-catalog-transactions-masstree-qualified-01.json` binds 200 source inputs
and native artifacts. Local writer admission remains distinct from distributed
certification. Existing callers pass ten storage cases and 16 runtime alias
histories, with strict storage Clippy, on the 330 inputs recorded by
`sql-catalog-masstree-runtime-qualified-01.json`.
The next checkpoint adds typed alias writer operations to the
storage contract and both native adapters, then routes distributed adoption
through the existing retained participant. Keep original routing claims and
observations until all owners certify. Both native engines now stage tentative
admission, confirm exact attempts and cancel without discarding observations.
Pending aliases permit immutable reads but cannot write or complete. RocksDB
defers scanner reservations until confirmation, and Masstree preflights malformed
attempts before entering the retained frame. The gate passes 152 default/181
protocol core tests, 88 RocksDB, 70 Masstree and 68 wrapper cases, strict Clippy
and four doctests. `sql-catalog-adoption-qualified-01.json` binds 201 inputs and
native artifacts, with 19 new tests. This closes local cancellation; the shared
storage adapter contract is now implemented. Shared conformance histories
exercise bound aliases through both native adapters. RocksDB sends operations
on the participant's existing owner lane, preserves physical/logical table-ID
bindings and folds original point/range timestamps into the commit dependency.
Pending admission cannot seal a read-only participant or accept ordinary
mutations in its reserved catalog, including otherwise ineffective inserts and
removes. The shared gate passes 17 RocksDB and 19 Masstree storage cases,
including 19 new histories, plus 88 native RocksDB cases, the model contract,
strict Clippy and the storage ownership doctest. Both engines also pass all
183 runtime regression cases, including the existing 16 catalog-view histories.
`sql-catalog-storage-qualified-01.json` binds 338 source inputs and their
native artifacts. Fetch23 still finds mainline `8fbd65013` already included.
Runtime alias reads now bind at successful capture confirmation and use the
original native participant for points and scan pages. Both engines pass all
18 alias histories with strict runtime Clippy; two new histories check bounded
capture cancellation, repeated confirmation and pin release. The 339-input
record is `sql-catalog-binding-qualified-01.json`. These reads retain native
observations for writer adoption.
The runtime now stages writer admission on every owner, checks catalog facts,
then confirms the pending owners. Typed refusal cancels every pending change
while preserving prior modes and private effects. Uncertain replies require
resolution of the original transaction. Alias mutations use its existing
native rows and canonical redo; late capture and scope extension retain its
original authority and earlier writes.
Shared-KV alias visibility, savepoints and retained exports, alias-aware reader
exclusion, and Turso ATTACH remain in progress. They must pass all 24 pinned
SQLite reference histories and the applicable failure controls before ATTACH
is qualified. The distributed writer checkpoint passes 183 protocol tests,
215 runtime histories and 100 shared-KV histories on each engine, plus strict
core, runtime and KV Clippy. Its 380-input record is
`sql-alias-writers-qualified-01.json`. The runtime suites include 30 new writer
histories and all 48 catalog-view histories per engine. Fetch24 still finds
mainline `8fbd65013` already included. The preceding full SQL composition gate
remains bound to `224e2e862`; this checkpoint does not rerun that gate.
The shared KV checkpoint now exposes alias capture, admission, point/page access
and immutable exports. Its staged map and global undo stack retain independent
alias targets through savepoints and completion. The full gate passes 184 protocol
tests, 57 staging models, 219 runtime and 120 KV histories per engine, and strict
core/runtime/KV Clippy. The 387-input record is `sql-alias-sessions-qualified-01.json`.
It includes 20 new KV alias histories and four immutable-export histories per
engine. Fetch25 finds mainline `8fbd65013` already included. Alias-aware exclusion,
joint retained successors and Turso ATTACH integration remain required.
Distinct alias readers and exact all-owner reader exclusion now pass the full
412-input gate. It covers 185 protocol tests, 31 reader-registry cases, 57 staging
models, 230 runtime histories and 126 KV histories per engine, plus strict
core/runtime/KV Clippy. Typed refusal preserves private effects and savepoints;
uncertainty retains the original resolution identity. The two new durable cases
retain per-catalog gates through lost prepare and commit replies.
The tracked upper audit maps all 60 moved call sites and checks 771 sites in
75 adapter files. All 118 stages pass in 211.673 seconds. Source-bound results
are `sql-alias-reader-integration-qualified-01.json` and
`sql-alias-upper-qualified-01.json`. Fetch26 finds mainline `8fbd65013` already
included. Implement joint retained alias successors and connection exclusion
before wiring ATTACH. These component results do not replace full SQL composition.
Eight more pinned SQLite histories now specify alias connection membership and
explicit BEGIN. An idle duplicate blocks WAL-to-DELETE, while explicit IMMEDIATE
and EXCLUSIVE BEGIN fail with SQLITE_BUSY and keep autocommit when the same
physical catalog appears twice. Detach releases that duplicate membership. These
cases supplement the earlier 24 and require per-alias connection ownership.
Alias connection membership now retains separate claims without snapshots or
epoch pins. Exact provider/scope/source binding precedes its writer admission;
stronger exclusion waits for granted data-reader gates on all owners first.
The full 417-input gate passes 186 protocol tests, 31 reader-registry cases,
57 staging models, 242 runtime histories and 131 KV histories per engine, plus
strict core/runtime/KV Clippy. The source audit retains all previous checks and
covers 838 sites in 78 files. All 118 upper stages pass in 211.227 seconds.
The records are `sql-alias-connections-integration-qualified-01.json` and
`sql-alias-connections-upper-qualified-01.json`. Joint retained successors and
SQL ATTACH remain required; these results do not replace full SQL composition.
Joint retained aliases now share one successor attempt. Read-only aliases retain
their old data and prior committed overlay; only the selected writer must still
match current publication facts. An inherited export becomes readable after its
new attempt acknowledges completion, while unknown completion fails only that
new handle. The full 420-input gate passes 186 protocol tests, 31 reader-registry
cases, 57 staging models, 242 runtime histories and 144 KV histories per engine,
plus strict core/runtime/KV Clippy. This includes 13 new successor histories per
engine. All 118 upper stages pass in 220.217 seconds, with 910 checks across 80
adapter files. The records are `sql-alias-successors-integration-qualified-01.json`
and `sql-alias-successors-upper-qualified-01.json`. SQL ATTACH routing and full
SQL composition remain required.
Main catalog SQL operations now use the shared alias contract for reads,
writes, retained successors, reader exclusion and connection membership.
Metadata initialization still uses one ordinary scoped transaction. The full
685-input gate passes 179 adapter, 8 replication, 8 distributed, 36 SQLite
comparisons and 144 KV histories per engine, with strict SQL Clippy. The record
is `sql-main-alias-qualified-04.json`. The immutable alias range cache retains
its original scope and OCC dependency; it passes all 92 RocksDB component tests.
Turso now exposes catalog operations separately from its connection-wide session.
Only the session owns reservations, savepoints and completion. Patch 0047 passes
168 logical models; the matching Mako catalog-state refactor passes strict SQL
Clippy and seven native successor/journal histories. The next implementation
binds configured attachment names to catalog handles and routes every persistent
database ID through the common owner. Schema preparation must keep attached
catalog data snapshots lazy and preserve the connection's symbols and dialect.
Full corpus, main checkpoint behavior and application API work remain required.

The core reader registry has a separate alias ownership checkpoint. Same-origin
sibling readers now block an alias writer's exclusion, while its own alias and
original capture authority remain exempt. Exact completed-source exemptions,
bounded admission and recovery retain their original identities. Its 31
reader-exclusion histories include eight new alias cases; 183 protocol library
tests, strict Clippy and all 92 protocol decision proofs pass. Both new semantic
rejection controls fail as intended. The record is
`sql-alias-readers-core-qualified-01.json`. The combined runtime and upper
results above supersede this core-only checkpoint. SQL integration remains
required for SQLite DELETE-mode behavior.

- Turn the compatibility inventory into executable cases with an owner layer
  and exact expected result. Run the applicable upstream Turso corpus and SQLite
  differential, SQL logic, and API tests against the Mako backend.
- Close upstream frontend gaps needed for the target version, including
  `WITHOUT ROWID`, generated columns, window behavior, collations, view triggers,
  and extension differences. Maintain or upstream fixes as appropriate.
- Qualify statement conflict behavior, deferred constraints, nested triggers,
  schema invalidation, multiple active statements, and user-defined functions.
- Implement and test the requested C API/bindings and storage-facing operations
  listed above. Separate SQL compatibility from physical file representation.

Exit: every required inventory item passes. Remaining exceptions prevent a
full-compatibility claim; do not silently redefine the target as a subset.
Publish interim experimental support with exact limits while closure continues.

### Phase 7 Performance packaging and maintenance

- Measure point operations, indexed lookups, range scans, joins, write contention,
  concurrent writers, and representative OLTP in matched local/distributed runs.
  Compare direct Mako KV, stock Turso, and stock SQLite where meaningful.
- Record SQL overhead, RPC counts, throughput, latency percentiles, abort rates,
  memory, and scaling. Optimize batching and prefetch only after correctness;
  never weaken read validation or durability to improve a benchmark.
- Package the pinned dependency and patch series, connection API, shell,
  examples, operational recovery instructions, and compatibility matrix.
- Define a repeatable Turso upgrade procedure: replay patches, rerun backend
  tests, compare compatibility, and run the Mako integration/failure gates.

Exit: reproducible artifacts, documented measurements and limitations, matching
source/evidence hashes, and a repeatable upstream update process. Performance
targets are set from controlled baselines, not invented before measurement.

## Pacing and checkpoint discipline

Use evidence-based milestones rather than calendar promises. Advance one
phase at a time. During execution, each work session should complete one
reviewable change and the checks that establish its behavior. Split phases 2,
3, 5, and 6 into smaller checkpoints as their inventories expose the work.

At each checkpoint:

1. State the behavior being added and the failing case or missing contract.
2. Make the smallest coherent implementation change, with its focused checks.
3. Run those checks in the build container against a fixed source revision.
4. Record changed paths, source identity, commands, outcomes, and known gaps.
5. Update this plan with the next concrete action before moving on.

At stable checkpoints, fetch `origin/mako-dev` and merge new mainline commits
into `feature/turso-sql`. Commit each qualified change before integration,
record the old and new mainline revisions, and rerun the checks affected by
the merge. Never update another worktree to perform this synchronization.
Check for mainline changes before starting a new phase and before delivery.

Do not move past failed exit checks to accumulate more features. For a repeated
failure, reduce it to a reproducer and revise the affected contract. A necessary
read-model or comparison redesign becomes a named subphase, not a hidden detour.
Resume from the recorded checkpoint without repeating qualified work unless
dependencies or source changes invalidate it. Routine implementation choices
do not need repeated approval; surface changes to the agreed compatibility or
architecture target rather than making them silently.

The combined WITHOUT ROWID checkpoint resolves the UNIQUE-index REINDEX panic
and qualifies foreign-key operations on both engines. Recursive triggers,
writable views, TEMP lifecycle and CREATE text now have qualified frontend
changes. Their combined Mako gate found a TEMP-trigger/RETURNING ordering bug.
Its frontend fix is qualified and the unchanged history now passes through
Mako on RocksDB. ADD/DROP COLUMN text preservation is independently qualified
with 156 logical models, 24,035 native SQL cases and four instruction comparisons.
Its Mako integration includes the explicit dialect delegate, and the unchanged
schema differential plus all 39 new SQL cases pass on RocksDB.
Both root41 adapter gates pass 165 native, six replication, seven distributed,
36 differential and 86 shared-KV histories per engine, plus strict Clippy.
Frontend42 and its Mako page-size provider are now integrated. Eight native
histories, first-write leader loss, the existing connection-fence history,
fixture import and 41 storage tests pass on the relevant focused paths. The
original 35-case TEMP file passes unchanged, including its page-size regression.

The semantic rename frontend is qualified and committed at `cbade4cff`.
It passes 163 logical models, 15 rewrite helpers, 45 parser tests, three formatter
tests, 1,874 core tests, 24,110 native SQL cases, 644 shared PostgreSQL cases and
four instruction comparisons. Its Mako integration explicitly delegates the
formatter. Two native histories, one leader-loss history, the original schema
differential and all 75 added SQL controls pass on Masstree.

The first combined candidate, inputs05, failed the original journal-transition
connection-opening test because its opening format read acquired SQL reader
admission. A new shared-KV metadata operation certifies one scoped point through
ordinary OCC/2PC before returning it, without retaining a SQL view or membership.
The original case and two new native histories pass, as do three KV ownership,
exclusion and uncertain-completion histories. The replacement full run uses the
265 inputs in `sql-temp-schema-inputs-06.json`: 177 native, eight replication,
seven distributed, 36 differential, 89 KV, strict Clippy and 2,731 selected SQL
cases per engine. It retains every prior 2,656-case input byte-for-byte. The latest
mainline fetch and no-op merge are recorded in `sql-temp-schema-mainline-07.json`.
Cached metadata preparation under exclusion and the isolated catalog-spelling
candidate still require frontend qualification.

After staged/queued retained completion passes, begin phase 3's catalog and
cursor implementation while the remaining phase 2d transaction-mode and error
histories stay open. This lets the first real SQL integration exercise the
qualified read contract before every compatibility item is finished. Unsupported
operations must still fail explicitly before effects. This ordering does not
close phase 2, lower the full compatibility target, or waive phase 4's two-engine
and phase 5's recovery exit checks.

| Phase | Status | Next evidence needed |
| --- | --- | --- |
| Planning | Complete | Plan reviewed against current source boundaries |
| 0 Baselines | Complete | [Baseline evidence](../testing/turso-sql/baseline.md), pinned source, storage and compatibility inventories |
| 1 Turso separation | Complete | [Dispatch evidence](../testing/turso-sql/logical-dispatch.md), mapped model SQL, explicit errors and native regressions |
| 2 Shared transaction contract | In progress | Remaining statement/cursor lifecycle, cancellation and application API mapping |
| 3 SQL storage | In progress | Logical trees, native SQL, ownership and initial schema/index races pass; broader SQL, large records and reclamation remain |
| 4 Single shard | In progress | Both engines pass SQL/KV/CLI histories; broader lifecycle, recovery and sanitizer coverage remain |
| 5 Distributed recovery | In progress | Prepared participant loss, pre-prepare crashes, interrupted SQL migration and active cursor failures |
| 6 Compatibility | In progress | Full Mako corpus, unsupported fixture forms and remaining SQL/application API gaps |
| 7 Delivery | Not started | Measurements, packaging, and upgrade rehearsal |

## Validation and evidence

Follow the [development guide](../developer/development.md). Builds, executable
tests, and proofs run inside the build container. Use this worktree's build
outputs, data directories, and owned processes. Keep source fixed while a
qualification run is executing and preserve failed logs.

Keep small shared-contract/protocol tests in the bounded upper gate. Turso's
full build, SQL differential corpus, native adapters, sanitizers, and cluster
failure campaigns belong in separate gates. Do not make the five-minute upper
gate compile Turso or physical engines.

Existing commands to select by changed behavior include:

```sh
./docker_build.sh ci upper
./docker_build.sh ci nativeRust
./docker_build.sh ci replication
```

Add focused SQL build/test commands as part of phases 1 and 4 and document
their actual names then. Use existing fresh-process runners where native state
can be poisoned. Run relevant Clippy, source/dependency audits, and sanitizers
for changed production boundaries. Broaden checks after meaningful integration
changes, not by repeatedly running unrelated suites.

Maintain implementation evidence under `docs/testing/turso-sql/` as it is
produced: source and dependency pins, test corpus identity, commands, raw logs,
reproducers, failure schedules, compatibility results, and benchmark settings.
Use history/invariant checks for concurrency. Sequential SQL-result agreement
alone does not establish transaction correctness.

Phase 2b now has explicit retained views over Rocks participants, with native
histories for controlled partial installation, authority loss and migration.
Staged effects, savepoints and bounded continuation now pass model and native
checks over that view. Queued commands now pass model and native checks as well.
Unprepared attempts whose participant leases were lost now save Abort and can
resolve after authority returns. One owned worker retries pending outcomes and
reclaims their slots and pins after confirmation. Phase 2c has passed on Rocks.
Phase 2d's first frontend change preserves writer completion timing and surviving
read cursors in the logical model, including I/O during commit and read-view
release. The native adapter now passes initial Rocks histories. Transaction modes, broader
schema refresh and remaining error-state histories still need qualification.
Connection/progress interrupts now pass focused model, native and SQLite checks;
distributed cancellation schedules remain part of the recovery gate.
Masstree capture, sealing and exported snapshots now pass 73 native component
and adapter cases, 66 SQL histories and six SQLite differential cases. This
[checkpoint](../testing/turso-sql/masstree-read-view.md) remains incomplete:
the shared KV distinct-key insertion history fails, and a writer diagnostic
shows substantial contention in snapshot bookkeeping. The upper gate timed out
near its final controls; broad sanitizer qualification was interrupted for the
mainline integration. The [HLC integration](../testing/turso-sql/hlc-mainline.md)
now carries mainline `d056dccf8` through the SQL contracts while keeping certified
views separate from relaxed historical reads. Its native, runtime, SQL, KV and
CLI regressions, dependency/lint audits and bounded upper gate pass. The gate
finishes all 114 stages in 202.204 seconds on 32 logical CPUs. The
[point-validation checkpoint](../testing/turso-sql/masstree-point-validation.md)
now fixes distinct-key absence conflicts and maximum-key scan boundaries. It
passes 105 native cases, 98 component UBSan cases, the 70-case shared KV inventory,
and the Masstree CLI checks. The legacy scan characterization now asserts each
engine's ordinary OCC behavior; a separate retained paging history enforces the
same fixed-view requirement on both. The [writer-counter checkpoint](../testing/turso-sql/masstree-writer-lanes.md)
removes the metadata mutex from ordinary row writes. Its matched release
comparison improves eight-writer throughput by 2.48 times without a retained
view and 1.57 times with one. It passes 86 adapter/storage cases, 110 focused
ASan cases and complete Masstree SQL, differential, KV and CLI runs. TSan cannot
start in this container, and eight-writer scaling still trails four writers.
The [MEMORY policy checkpoint](../testing/turso-sql/memory-policy.md) then passes
68 SQL histories, six SQLite comparisons and the CLI suites on both engines.
The [journal-query checkpoint](../testing/turso-sql/journal-query.md) then matches
suspended PRAGMA lifetime, statement rollback, schema reprepare and failed
completion. Both engines pass 77 SQL histories, six SQLite comparisons and the
CLI suites. Turso passes 68 logical model cases, 1,870 core cases and 23,360
native corpus cases with 873 existing skips. The subsequent
[row-bounds checkpoint](../testing/turso-sql/row-bounds.md) fixes unchecked column
indices in the core Rust API, with 1,874 core cases, 68 model cases and four
focused native histories on each engine. The
[connection membership checkpoint](../testing/turso-sql/connection-leases.md)
then passes 116 runtime histories, the full 77-case KV and 78-case SQL inventories
on both engines, six SQLite comparisons and each CLI suite. Its upper gate
passes 114 stages in 210.577 seconds. The 68-history transition oracle is now in
CI. Connection leases preserve original authority without retaining storage or
log admission pins and fail permanently after uncertain completion or lease
loss. The [embedded replica integration](../testing/turso-sql/embedded-mainline.md)
then merges mainline `8fbd65013`, shares its replica controls through `mako-kv`
and fixes a Masstree bookkeeping limit that broke 10,000-key atomic batches.
It passes all 65 facade cases, strict runtime/KV/facade Clippy and focused KV/SQL
histories on both engines. The
[connection-exclusion checkpoint](../testing/turso-sql/connection-exclusion.md)
then binds both exclusion domains to durable prepare, recovery and physical
completion. A fresh transaction can exempt its original completed connection
without inheriting the connection's old read view. It passes 131 runtime cases
plus two added binding/capacity histories, 37 focused protocol cases, all 83 KV
and 78 SQL histories on both engines, six differential cases and each CLI suite.
Its upper gate passes all 116 stages in 216.464 seconds. Mainline remains at
the already merged `8fbd65013` after a fresh fetch. The
[runtime journal transition checkpoint](../testing/turso-sql/journal-transitions.md)
then qualifies that ownership through the frontend. Both engines pass 92 SQL
histories, six differential cases and each CLI suite. The 96-history SQLite
oracle, 26 storage cases, 71 frontend model cases, 1,874 core cases and 23,360
upstream SQL corpus cases pass, with nine core ignores and 873 corpus skips.
The [journal-options checkpoint](../testing/turso-sql/journal-options.md)
then passes 100 SQL histories and six differential cases on each engine, both
CLI suites and 215 SQLite reference histories. Turso passes 72 model cases,
1,874 core cases and 23,360 corpus cases, with the same ignores and skips.
The [SQL replica checkpoint](../testing/turso-sql/replication.md) then passes
four recovery histories plus the child entry point on each engine, including
lost-response resolution and original connection fencing after a partition.
Its local header/row/schema test and 99-history SQLite transition oracle pass.
The [multi-owner checkpoint](../testing/turso-sql/distributed.md) then passes
four histories on each engine for cross-owner row/index/catalog changes,
split-index scans, migration drainage and original lost-commit resolution.
The [constraint-code checkpoint](../testing/turso-sql/constraint-codes.md) fixes
the exposed error formatting gap and passes all 103 native SQL tests, six
differential cases, both distributed targets and the CLI suites on each engine.
Its SQLite 3.50.4 oracle passes 15 reference histories. The
[prepared recovery checkpoint](../testing/turso-sql/prepared-recovery.md) then
fixes stale admission routing after restart and qualifies original commit
resolution with a partially installed distributed SQL transaction. Both
engines pass the expanded SQL target, native migration/recovery cases, selected
Rocks API migration cases and the upper gate. The
[Mako corpus runner](../testing/turso-sql/corpus-runner.md) now passes an initial
140-case upstream slice and its native isolation/lifecycle test on both engines.
Strict Clippy and production dependency checks pass. The
[read-only checkpoint](../testing/turso-sql/readonly.md) adds fixed connection
access, reserved read-view capture and cursor cleanup. Both engines pass all
111 native SQL tests, six differential cases, eight production read-only cases
and an expanded 147-case Mako corpus slice. The 74-case logical model and
1,874-case core suite also pass. Read-only WAL journal-transition file-lock
error mapping, TEMP and defensive configuration remain open. The
[typed-fixture checkpoint](../testing/turso-sql/corpus-fixtures.md) now imports
ordinary SQLite fixtures into Mako and gives each case an isolated clone. Both
engines pass 158 selected upstream cases and four generated-default cases,
including full-table filtering over 10,000 users. The work also fixes repeated
RocksDB range-timestamp scans; its 43 component cases, 111 native SQL cases,
six differential cases, both distributed targets, 85 shared-KV histories and CLI
checks pass. The [schema-version checkpoint](../testing/turso-sql/schema-version.md)
adds transactional assignments, signed wraparound, cache refresh from each
connection's certified view and fixture imports with arbitrary schema cookies.
Both engines pass 117 native SQL cases, seven differential cases, replica and
multi-owner recovery, CLI checks and the 158-case corpus slice. The 79-case
logical model and 1,874-case core suite also pass. The
[query-only checkpoint](../testing/turso-sql/query-only.md) then matches
preparation, execution and literal conversion, preserving accepted I/O and
existing private transactions. Both engines pass 121 native SQL cases, eight
differential cases, CLI checks and an expanded 196-case corpus slice. The
85-case logical model and the core suite pass. The first full Mako corpus
probe stops after 43 passes on `affinity-any-strict-index-comparisons`. The
[integrity checkpoint](../testing/turso-sql/integrity.md) resolves its unsupported
PRAGMA by checking Mako's logical objects before Turso's SQL semantic checks.
Its 36 storage tests, 88 logical models and 1,874 core tests pass. Both engines
pass 124 native SQL cases, nine differential cases, replica/distributed recovery,
85 shared-KV histories, CLI checks and an expanded 283-case corpus slice. A
separate upstream integrity file passes 22 cases and preserves two ATTACH
feature-gate failures. The next empty-database discovery run reaches a
4,000-row aggregate at the 4,096-object staged limit. The
[larger-statement checkpoint](../testing/turso-sql/large-statements.md) raises
SQL's object allowance while retaining byte/undo/prepare budgets, and removes
repeated base-scan work. Both engines pass 126 native SQL cases, nine differential
cases, replica/distributed recovery, 86 shared-KV histories, CLI checks and an
88-case focused corpus slice. The shared models, Rocks transaction component
and native Rocks facade also pass. Continue the Mako corpus and preserve its
next failure. The continuation passes 191 cases and reaches the disabled
WITHOUT ROWID feature. The
[primary-tree checkpoint](../testing/turso-sql/without-rowid-primary-trees.md)
now routes those tables through logical cursors and fixes record affinity order
and primary-key collation overrides. Its 90 model tests, 1,874 core tests and
23,404 native Turso corpus cases pass. Both Mako engines pass focused native and
SQLite differential histories plus 125 corpus cases. The next checkpoint adds
DELETE by retaining composite primary keys before mutation and re-seeking them
around BEFORE triggers. The [DELETE checkpoint](../testing/turso-sql/without-rowid-delete.md)
also rejects hidden OLD/NEW rowid aliases while preserving real columns with
those names. Its 93 logical models, 1,874 core tests and 23,417 native Turso SQL
cases pass. Both Mako engines pass 130 native histories, 12 SQLite comparisons,
the replica/distributed suites, 86 shared-KV histories and 374 selected SQL cases.
The recorded DELETE selection defers one TEMP case and excludes one Turso MVCC
extension case. The [UPDATE checkpoint](../testing/turso-sql/without-rowid-update.md)
now retains primary-key targets and UPDATE FROM values, with trigger re-seeks
and corrected RETURNING row images. Its exact packaged frontend tree passes
95 models, 1,874 core tests and 23,431 native Turso SQL cases. Both Mako engines
pass 133 native histories, 15 SQLite comparisons, replica/distributed recovery,
86 shared-KV histories and 700 selected SQL cases. Four ATTACH cases remain
deferred, and five existing RETURNING cases require the CLI backend. The
[combined WITHOUT ROWID checkpoint](../testing/turso-sql/without-rowid-dml.md)
then adds complete secondary locators, UNIQUE constraints, schema changes,
stored-order input conversion, both conflict operations and foreign keys.
Its final frontend passes 116 models, 1,874 core tests and 23,654 native SQL cases. Both Mako engines
pass 147 native histories, 25 SQLite comparisons, replica/distributed recovery,
86 shared-KV histories and 1,955 selected SQL cases. The selection retains its
TEMP/ATTACH, WAL-checkpoint, CLI and extension exclusions. The trigger/view
checkpoint implements recursive-trigger configuration; its remaining Mako
gates remain required before full compatibility. The original stored-schema
comparison now passes with the following checkpoint's CREATE-text fix.
The [TEMP and schema-text checkpoint](../testing/turso-sql/temp-and-schema-text.md)
adds qualified private TEMP lifecycle and pragma patches to the feature
worktree. CREATE-text frontend checks pass, including 23,876 native SQL cases;
combined Mako qualification remains in progress. Keep physical-file tests,
frontend gaps and Mako storage failures
distinct in the recorded results.
The prior 23,360-pass corpus uses native Turso storage. Remaining phase 5 crash/migration histories, full sanitizer coverage,
the C API and the remaining phase 4 lifecycle checks stay open.
Shared transaction
types, sessions and runtime ownership now live in `mako-kv`; existing Rocks
API entry points and re-exports remain supported. The model now executes ordinary SQL and rollback
through logical sessions; unmapped native storage operations are rejected.
Phase 1 passed its model and native regression gates. SQL must not reach Mako
clients until phase 2 qualifies reads visible before commit.
Source preparation and SQL checks are available through
`scripts/sql/prepare_turso.py` and `ci/sql.sh`.

[yesquel-paper]: https://cs.nyu.edu/~mwalfish/papers/yesquel-sosp15.pdf
[yesquel-code]: https://github.com/mkaguilera/yesquel/blob/master/src/dtree.cpp
[turso-cursor]: https://github.com/tursodatabase/turso/blob/a574b02af3fd637a620b62525c6b62250c887654/core/storage/btree.rs#L723
[turso-executor]: https://github.com/tursodatabase/turso/blob/a574b02af3fd637a620b62525c6b62250c887654/core/vdbe/execute.rs#L4497
[turso-compat]: https://github.com/tursodatabase/turso/blob/a574b02af3fd637a620b62525c6b62250c887654/COMPAT.md

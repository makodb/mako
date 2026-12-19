# Journal changes through the SQLite C API

The C test runs the same source against SQLite 3.50.4 and the public
Mako adapter. In a prepared build container, run

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures journal-transitions
```

For native testing, use the native build environment for each engine and
run `bash ci/sql.sh native-c-fixtures --suite journal-transitions`.
The [fixture](../../../sql/mako-sql-capi/tests/c_journal_transitions.c)
lives with the adapter. The fixture builder resolves specs with
`"source": "adapter"` under the adapter tests directory. Existing specs
default to the pinned frontend's C tests. Both executables use the same
captured source.

## Busy statements

A refused journal change returned the right SQLite error code, but the
statement still appeared busy. The first comparison failed eight of
14 cases. Adding callback counts, direct step retry, writer conflicts
and a handler requesting one retry exposed 12 failures in 18 cases.

| Peer condition | DELETE to WAL | WAL to DELETE |
| --- | --- | --- |
| Open only | Succeeds | Succeeds |
| Prepared or completed read | Succeeds | Busy without callback |
| Active table reader | Busy handler can retry | Busy without callback |
| Reserved writer | Busy without callback | Busy without callback |

Patch 0190 makes the refusal terminal once the handler declines or no
handler applies. The adapter tells Turso when a rollback writer obtained
a reservation and is waiting for readers. A waiting writer can use the
connection's busy handler. A refused statement reports
`sqlite3_stmt_busy() == 0` and retains the failure for `sqlite3_reset()`.
Both explicit reset and a subsequent direct step can restart the change.

The comparisons also check active and idle peers, a deferred
`sqlite3_close_v2()` while a prepared statement or cursor survives, the
transaction state at the result row, the final mode on a fresh connection
and the sum of the stored values.

| Check at patch 0190 | Result |
| --- | --- |
| Turso core | 1,906 passed, nine ignored |
| Logical storage | 266 passed |
| Adapter and C components | 160 passed |
| Model C comparisons with rollback publication controls | 33 cases, 298 observations matched |
| Native C comparisons | 18 cases, 98 observations matched per engine |
| Native journal and alias histories | 34 passed per engine |

The [first manifest](journal-busy-logs.sha256) includes the unsuccessful
runs and strict Clippy results for the owned adapter and model code.
It also captures a follow-up probe. Releasing the blocking reader in the
handler allowed a successful retry. Starting a third reader before that
release returned success on Mako and SQLITE_BUSY on SQLite. The original
implementation had already rolled back the candidate when it invoked the
handler. Keeping the same reservation across retries requires explicit
ownership and cancellation in the VM.

## Holding a pending reservation

Patch 0191 fixes the three-connection case. The Mako provider returns
a pending change to the journal opcode only when a Reserved writer
entering WAL is waiting for readers. The statement owns that candidate,
including the original transaction ID, while the callback runs and
while the VM sleeps. The provider releases its session mutex before
the callback. A retry checks the connection, catalog, transaction state
and generation before it resumes the original request. A new reader gets
SQLITE_BUSY until cancellation or successful transition. The owner of
the prior read can still finish.

A declined wait, interruption, reset or statement drop abandons the
candidate. The shared Rust history verifies that a third connection
can read again and that the original reader can finish. A separate mock
test loses a rollback reply after two attempts, verifies the unchanged
reservation and resolves Abort under the original ID. The connection
remains fenced after the lost reply.

The first interruption test stepped immediately after receiving
`StepResult::Sleep` and failed while the timer was still active. The
corrected test waits for the returned duration before checking for
`StepResult::Interrupt`. The failing run remains in the
[reservation manifest](journal-wait-logs.sha256).

| Check at patch 0191 | Result |
| --- | --- |
| Turso core | 1,906 passed, nine ignored |
| Logical storage | 266 passed |
| Adapter and C components | 162 passed |
| Model C comparisons with rollback publication controls | 35 cases, 309 observations matched |
| Journal C comparisons | 20 cases, 109 observations matched on the mock and each engine |
| Native cancellation and related histories | Five passed per engine |

The native rerun used the combined build with both engines enabled.
The two new C cases use the peer to release its read transaction in
the callback. One also attempts a third read before release.
The model does not exercise lease maintenance or crash recovery.

The focused command `SQL_BUILD_DIR=/build bash ci/sql.sh dev journal_wait`
took 0.6 seconds in the warm container run. Cargo reported 0.43 seconds
for the build and the two tests completed in 0.06 seconds. Each native
comparison and five-test group took about 163 seconds including builds.
These groups have different coverage.

## Attached catalogs

The separate probes `sql-journal-attach-probe-01` and
`sql-journal-attach-probe-02` are recorded in the reservation manifest.
Both exposed premature publication before patch 0192. The first observed three differences in eight
histories. The second included per-catalog transaction state and
uncontended controls. All 12 histories showed differences.

With two persistent DELETE catalogs and a reader on main, an unqualified
switch to WAL returned SQLITE_BUSY. Both adapters reported WAL for aux
on the original connection. After releasing the peer and retrying, a
fresh connection saw DELETE for aux on SQLite and WAL on Mako.
In the uncontended case SQLite reported a write transaction on both
catalogs at the first result row. Mako had already committed aux.

This distinguishes the earlier cached-mode test from durable publication.
Patch 0192 removes the intermediate commit. Turso identifies an earlier
transition owned by the same statement. Mako extends that transaction's
catalog scopes and admits the next alias. If admission waits for readers,
the pending change holds the original writer and all earlier headers.
A later refusal can leave a cached mode visible on the connection while
the stored headers roll back together. Correcting a stale cached mode
on a later catalog cannot downgrade an earlier writer to a reader.

Run both sets of checks in the prepared build container.

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev attached_journal
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures journal-transitions journal-attached
```

The [model history](../../../sql/mako-sql/tests/model.rs) checks that two
different catalog scopes hold the same transaction ID at the result row
or while admission waits. It checks the original decision through each
database after commit, interrupt, refusal, reset, drop and a lost commit
reply. Fresh connections check both stored modes and table contents.

The [native fault test](../../../sql/mako-sql/tests/support/private_attachments.rs)
previously injected reply loss at the first intermediate commit. It now
checks that peers on both catalogs get SQLITE_BUSY at the result row,
then drops the reply at the shared decision. The original ID resolves
to Commit through each catalog, the owner remains fenced against replay
and fresh connections see WAL on both. This covers lost replies. The separate
crash tests below cover failure of the attached owner.

| Check at patch 0192 | Result |
| --- | --- |
| Turso core | 1,906 passed, nine ignored |
| Logical storage | 266 passed |
| Adapter and C components | 163 passed |
| Model C comparisons including rollback publication | 47 cases, 405 observations matched |
| Journal C comparisons on each engine | 32 cases, 205 observations matched |
| Native SQL histories on each engine | Ten passed |

The [manifest](journal-attached-logs.sha256) records the probes, draft
diffs, checks and prepared tree `523987f8a879ac87d36bd1fab0eb11486d2dfca4`.
The initial native draft builds could not find the SQLite pin referenced
by the integration tests. Exposing the same workspace dependency directory
to the isolated build fixed the path. Both runs used the original pin.
The native Rust tests used the draft with the same Rust sources verified
during installation. The C tests ran on the installed adapter.

## Separate storage owners

The [distributed test](../../../sql/mako-sql/tests/support/attached_recovery.rs)
moves the entire auxiliary catalog to owner 1. Main remains on owner 0.
Both begin in DELETE mode. A connection requests WAL for both and reads
the result row. The test captures the original transaction ID and checks
that both owners participate in the decision.

| Loss of owner 1 | State at crash | Result after restart |
| --- | --- | --- |
| Before prepare | Coordinator has begun, with no decision | Abort, both headers retain DELETE |
| After the coordinator commits | Owner 1 has prepared and has no outcome yet | Commit, both headers report WAL |

The connection that lost the reply stays fenced. The test verifies
that attempting another query captures no replacement transaction.
After restart the coordinator resolves the original ID and the remote
participant reports the same outcome. Fresh connections on both owners
check the two journal modes, exact rows through both index and table
scans, integrity and the absence of unrelated schema changes. A later
write to both databases succeeds. The original ID still resolves to
its initial outcome.

The two schedules also run with the existing table, index and schema
changes. All four histories passed on RocksDB and Masstree. Strict owned
Clippy passed for the distributed and native SQL targets. The
[recovery manifest](journal-recovery-logs.sha256) identifies commands,
logs and source files. These tests do not cover loss of the coordinator
or every replicated failover schedule.

## Mixed modes and repeated attachments

Run `bash ci/sql.sh dev-c-fixtures journal-transitions journal-attached journal-mixed`
in the prepared build container. For the native command pass the three names
with separate `--suite` options. The 25 mixed cases compare 205 observations
with SQLite 3.50.4. Each checks the statement result, per-alias transaction
state, busy handler calls, reset, connection-local modes, a second execution
and durable modes and rows on fresh connections.

An unqualified change visits attached databases in reverse order, then
main. Three cases show why order matters.

* Both catalogs start in DELETE mode. A peer holds an exclusive lock on
  main. If the handler declines, the auxiliary connection cache reports
  WAL, even though the statement rolled back. Repeating the statement
  skips the cached WAL entry. Fresh connections report WAL on main and
  DELETE on the auxiliary database.
* When the handler releases that peer, the original statement succeeds.
  Both changes use the transaction that already staged the auxiliary
  header. A blocked first read instead starts a new attempt after the
  failed capture has rolled back.
* The same auxiliary catalog is attached as `aux` and `twin`. The
  later attachment stages WAL and blocks the earlier alias. The handler
  can decline immediately or retry once. The same lock prevents both
  attempts. Detaching `twin` lets the next execution succeed.

The first expanded comparison differed in ten cases. Tracing showed that
reprepare could acquire a main schema reader before running the first
journal opcode. Patch 0193 reuses initialized schema state and checks
connection health. The first draft queried the journal provider during
prepare and failed seven Turso model tests. The revised patch leaves
the journal callback at execution time, including for TEMP statements.

The adapter distinguishes waiting for read access from waiting for
readers to drain. During a wait for an additional catalog, the VM keeps
the original transaction. Resume validates the session generation,
catalog and transaction identity. Cancellation leaves rollback to the
VM. The existing reader-drain path retains the writer reservation.

The model fault tests distinguish two lost rollback replies. A lost
reply during initial capture prevents callback replay. A lost reply
during reset of a later wait fences the connection on the original
auxiliary transaction. Both IDs resolve to Abort. Tests also cover
drop, reset, interrupt and peer release. The interrupt test honors the
VM's requested sleep before stepping again.

| Check at patch 0193 | Result |
| --- | --- |
| Turso core | 1,906 passed, nine ignored |
| Logical storage | 266 passed |
| SQL and C API components | 164 passed |
| In-memory KV contract | 20 passed |
| Model C comparisons including rollback publication | 72 cases, 610 observations matched |
| Journal C comparisons on each engine | 57 cases, 410 observations matched |
| Native Rust journal histories on each engine | Ten passed |

Strict Clippy passed for the owned SQL, C API and mock KV targets.
The [manifest](journal-mixed-logs.sha256) includes the initial mismatches,
the failed fixture cleanup and interrupt timing checks, both frontend
drafts and final checks. The verified frontend tree is
`4ddbe0b6b1ec33017124452f76a58bd84ecb8cdb`. A warm run of
`bash ci/sql.sh dev journal` followed by the mixed C suite took 17.1
seconds with concurrent builds on this machine. The five Rust tests
themselves took 0.61 seconds. These commands use the in-memory KV
provider. Native checks still cover real lock admission and completion.

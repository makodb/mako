# Logical write failures and statement rollback

Status: isolated frontend correction passes focused checks on both Mako
engines; combined regression checks and integration remain open.
This does not raise the current 1 MiB record limit.

The full Mako corpus found three oversized-record savepoint failures. The
unchanged captured runner reproduces four reduced INSERT/UPDATE panics inside
BEGIN or SAVEPOINT; two autocommit controls return `TooBig` normally.
`sql-record-limit-before-02.json` retains those results and their histories.

A logical provider's write-generation marker records attempts, including
rejected or later-undone writes. Cancellation relies on that contract. The
frontend also used the marker to assert that a single-row statement without
a statement savepoint had not written before an ordinary error. Mako rejects
an oversized record after advancing the marker, exposing that assertion.

The issue also affects partial writes. A SQL row can require several KV
operations. REPLACE may remove the old row before its insertion fails, even
when the pager's statement-journal analysis permits omitting a savepoint.

The isolated draft `/build/turso-logical-write-rollback-draft` starts at frontend
commit `8f233f15a316f3c356fe762394adbc07881d08d2`. Its model injects `TooBig` at
the logical insertion boundary, either before changing data or after staging
the new row. Twelve tests cover INSERT, UPDATE and REPLACE inside BEGIN and
SAVEPOINT. They verify earlier uncommitted work, the old row, continued use of
the transaction, and committed data through another connection.

Before the correction, all twelve fail: eight INSERT/UPDATE cases panic and
four REPLACE cases retain an incorrect replacement or lose the old row.
`sql-logical-write-failure-before-01.json` and its archive retain the source,
executable, and failures.

The correction opens statement rollback protection for logical SQL writers,
including single-row writes that pager-specific analysis optimizes. It leaves
the attempted-write marker and BLOB-handle lifetime unchanged. Existing rules
for interrupts, allocation failures and conflict actions still determine
whether the whole transaction must end.

`sql-logical-write-failure-after-01.json` passes all twelve cases with the same
fixture. The regression run then passes 199 logical-storage tests and 293
statement lifecycle, reset, transaction-error, statement-journal, external API,
native-extension and BLOB tests. Those are model/native-Turso results; they do
not establish corrected behavior on either Mako engine.

Stage02 adds three model tests covering eighteen cleanup scenarios. Provider
out-of-memory errors before and after creating a statement mark roll back the
transaction and leave no marks behind. Interrupting a suspended accepted write
also clears the marks, discards the transaction, and permits a new transaction.
All 202 logical-storage tests pass; production code is unchanged from stage01.
These hooks return provider errors. They do not inject failures into frontend
allocations. The first interrupt probe assumed that a short synchronous write
must observe the request before finishing. SQLite permits such a write to
finish. The failed probe, its source and executable, and the corrected
suspension-based test are retained in the `sql-statement-mark-*` records.

Native fixtures now cover INSERT, UPDATE and REPLACE in autocommit, BEGIN and
SAVEPOINT, both with and without a secondary index. They check earlier rows,
index entries, continued writes and committed data through a new connection.
The unchanged-production baseline fails INSERT and UPDATE inside BEGIN and
SAVEPOINT on each engine. Autocommit and REPLACE controls pass. All eight
failing histories are copied and hash-verified in
`sql-record-rejection-native-before-01.json`.

The combined checkpoint, rollback and compound-order candidate passes all
nine native record cases on each engine. `sql-combined-native-focused-02.json`
retains the fresh production libraries, executables and results. The model's
partial-effect REPLACE failures remain distinct from the native controls,
which already passed before the correction. Broader native and standalone
regression runs then check the combined sources without further edits.

The broader native run finds a regression in five aggregate-error modes.
SQLite keeps rows completed before these errors because its statement-journal
analysis omits a journal. The added logical mark instead rolls those rows
back. Two reduced model cases reproduce this inside BEGIN and SAVEPOINT;
both pinned SQLite builds agree on the expected rows before and after commit.
The original native failures and two model failures are retained in
`sql-combined-native-failures-01.json` and
`sql-logical-rollback-policy-before-01.json`.

The next isolated correction distinguishes an extra storage safeguard from
the SQL statement journal. Logical cursor mutations record storage failures
on their statement mark. A safeguard still rolls those failures back, while
ordinary expression errors retain SQLite's existing policy. Both reduced
cases and all 204 logical-storage tests pass. Another 293 lifecycle,
transaction-error, extension and BLOB tests pass. The final core lint audit
retains the same 104 baseline diagnostics, with none added or removed.
Native requalification and integration remain required.

Actual allocator injection now reproduces process aborts in all six
INSERT/UPDATE/REPLACE cases inside BEGIN and SAVEPOINT when the frontend
statement-frame vector grows. Reserving capacity before creating the provider
mark makes all six return `SQLITE_NOMEM`, preserve committed rows, clear marks
and permit a later transaction to commit. All 208 logical-storage cases pass
with that isolated correction. The before executable, six abort logs,
corrected executable and complete model run are retained in
`sql-logical-mark-allocation-before-02.json`,
`sql-logical-mark-allocation-after-01.json` and
`sql-logical-mark-allocation-models-01.json`. The first driver
misnamed the test module; its successful build was reused for the corrected
selection without changing source.

The combined allocation and SQL-error policy draft passes all 210 logical
cases and 293 lifecycle, transaction-error, extension and BLOB cases. Its
allocator is registered only in the dedicated fault executable; the ordinary
integration executable also compiles with allocation metrics enabled.
`sql-logical-guards-combined-03.json` retains both fresh executables and the
complete results. Native qualification remains required. Other
frontend allocation failures during savepoint setup and cleanup remain open.
Review still identifies infallible allocation of a statement's shared status
and attached-schema snapshot collection. Provider-error hooks do not cover
those sites. Callback/error regression
checks, larger-record representation and reclamation also remain open.

The next combined candidate includes checkpoint stage04, logical stage04 and
the compound-order correction in thirty files. Two shared files require both
changes: the allocation-site enum and the separate allocation test targets.
`sql-corrected-combined-preparation-03.json` retains the combined patch and
complete frontend, provider and shared-runtime source hashes. The earlier
candidate stays unchanged while its broad native regression run finishes.

Fresh corrected binaries pass all nine record cases and all eight
aggregate-error modes on both engines. The focused native run finishes with
56 of 57 cases passing per engine and unchanged source hashes. All grouped
DDL, result-error, rollback-reader and projection checks pass. The original
full deterministic-DDL test reaches its unchanged 180-second deadline after
168 matching observations on RocksDB and 132 on Masstree, out of 192.
`sql-corrected-native-focused-01.json` retains both failures; the grouped
passes do not replace that test. The new standalone run
passes 602 selected integration tests, six actual frame allocation faults and
the checkpoint allocation regression. The full standalone SQL run completes
with 24,478 passes and 873 existing skips. Core tests pass 1,882 cases with nine
existing ignores; all eighteen binding tests pass. The C checkpoint and
projection comparisons, strict binding lint and PostgreSQL compilation pass.
Core lint retains 104 baseline diagnostics, with none added or removed.
`sql-corrected-standalone-01.json` records unchanged source hashes and all
completed checks. The earlier candidate's run is terminal, and four saved
histories recover successfully on independent copies without SQL replay.
Broader corrected native qualification is now running. It inherits both
focused DDL failures. These failures prevent integration.

Run the focused frontend regression with:

```sh
cargo test --locked -p core_tester --features io_memory_yield \
  --test integration_tests logical_record_failure_ -- --test-threads=1
```

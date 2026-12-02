# C statement cleanup

The C binding must return the statement's prior execution error from reset or
finalize, even after another statement changes the connection's diagnostic.
Cleanup must release an unfinished reader without evaluating its remaining
expressions. A busy write must remain unexecuted if its owner releases the lock
before cleanup. Only a later explicit step may retry that write.

The pre-fix C binding violated each contract. A separately compiled C program,
using the pinned official SQLite header, compared the archived Turso library
with the pinned SQLite amalgamation. It found eleven differences across 28
lifecycle observations. Both reset and finalize discarded constraint errors.
Finalizing after one row invoked callbacks for all three rows. A second program
found five differences across nine busy-write observations. Cleanup executed a
previously blocked update, so a later explicit retry incremented the row twice.

Patch 0061 stores the execution result on the C statement and uses the core
statement reset operation for cleanup. The core already handles buffered
RETURNING completion and transaction release. Cleanup failures take precedence
over the saved execution result. Successful reset leaves the prepared statement
available for a later explicit step. A null finalize is a successful no-op.
Successful step calls publish ROW/DONE on the connection diagnostic.

The final frontend tree is `a9ae7d6061920e665d606c4def76e624db16d1c7`.
Its C programs match all 28 lifecycle and nine busy-write observations from
SQLite. The ten scalar ABI controls still pass. Eleven default C unit tests,
one external-provider test, four engine-free Mako C binding tests, and strict
binding Clippy pass. The external-provider profile excludes native-file tests;
those tests pass in the default profile. Running both storage providers' tests
together previously contaminated the process-wide open registry.

Evidence in the build volume:

- `sql-capi-lifecycle-baseline-02.json` records the eleven original differences.
- `sql-capi-busy-cleanup-baseline-01.json` records cleanup retrying blocked writes.
- `sql-capi-cleanup-qualified-01.json` records all 47 passing C observations,
  exact executable/library archives, source hashes and unit/Clippy results.
- `sql-capi-provider-selection-failed-01.json` preserves the incorrectly combined
  provider test run and its executable before the profile guard was corrected.
- `sql-capi-draft-deferred-03.json` preserves the preceding frozen draft. Its
  waiting native qualifier stopped before compiling or executing native tests.

The shared C programs are part of the standalone Mako consumer. Native execution
against both Mako storage engines remains required. These frontend results do
not establish complete C API compatibility or qualify Mako's C runtime.

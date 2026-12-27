# Explicit step after errors and interruption

A later explicit `sqlite3_step` can restart a statement that previously stopped
with an error. A statement waiting on a lock can instead retain its current
execution position. Cleanup alone must not run either statement again.

A C comparison with pinned SQLite 3.50.4 found seven differences in 24
observations. After a primary-key violation, Turso kept returning the preceding
constraint error even after the caller removed the conflicting row. A short
query also missed a connection interrupt requested inside its first callback.
Repeated constraint errors, callback-error restart and busy-write retry already
matched SQLite and remain controls.

Patch 0066 uses Turso's execution state to identify terminal statements. A new
explicit step resets a terminal statement with its bindings retained and
discards its preceding result. Any new reset failure is returned and retained
for later cleanup. A running busy statement keeps its position. Explicit
reset/finalize still report the preceding execution error and do not retry SQL.

The frontend already checked connection interrupts at each step of a logical
Mako statement. The same check now covers the native storage profile, so short
queries observe an interrupt when the caller resumes them. The existing guard
still prevents an interrupt from preempting finalization once Halt has begun.

The frontend tree is `6684695918b7cdf1d43be05b5b37d0074cb4d5bb`.
The unchanged original C program passes all 24 observations. The shared consumer
version and the preceding 154 observations match SQLite. Default C 11, provider
one, Mako ownership four, strict binding Clippy and C11 syntax checks pass.
Core passes 1,874 tests with nine existing ignores. All 44 native extension,
49 statement lifecycle and 175 logical-storage model cases pass. The unchanged
randomized C oracle passes 64 scenarios with seed `0xDEC0DE` against pinned
SQLite 3.50.4.

The native uncertain-commit fixture now retains the failed COMMIT statement as
well as a completed UPDATE. Repeated steps before and after resolving the
original Commit must return IOERR under the original transaction identity.
Reopening must show one update. Native compilation and execution of this fixture
remain required on both engines; frontend comparisons do not prove that gate.

Evidence in `/build/logs`:

- `sql-capi-step-errors-baseline-01.json` retains the initial comparison, whose
  Turso run stopped at an assertion after the missing retry.
- `sql-capi-step-errors-baseline-02.json` records all 24 observations. Its reader
  reports a missing row as a comparison result, allowing the remaining controls
  to run after a mismatch.
- `sql-capi-step-errors-candidate-01.json` preserves the original C executable
  passing against the corrected library.
- `sql-capi-step-errors-inputs-01.json` records the 992 frozen source inputs.
- `sql-capi-step-errors-qualified-01.json` records the complete frontend checks
  and exact library, executable and source archives.
- `sql-capi-pinned-oracle-qualified-06.json` records the randomized comparison.

The shared native consumer now requires 178 observations. Builtin function
overrides, encoding preferences, function flags, aggregate/window callbacks,
private/URI opens, C attachment configuration and the wider SQLite C API remain
open.

Native qualification subsequently passes on both Mako engines. Each engine passes
all six fresh-process cases, the production C consumer with 178 exact pinned
SQLite observations, four Mako ownership tests, strict Clippy, the production
dependency check and C/C++ header checks. The source inputs and executable/library
archives are recorded in `sql-capi-step-errors-native-qualified-01.json`.

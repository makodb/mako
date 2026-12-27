# C function replacement and statement restart

Replacing an idle SQL function must release its old C user data during
registration, even if a prepared statement still refers to the old compiled
program. A callback cannot replace itself while its statement is executing.
An explicit `sqlite3_step` after `SQLITE_DONE` must reset and execute the
statement again with its bindings retained.

A separately compiled C caller found 12 differences in 33 observations against
pinned SQLite 3.50.4. The preceding frontend delayed destructors for prepared,
reset and completed statements, allowed replacement inside the first callback,
and left completed statements at `SQLITE_DONE` on subsequent calls.

Patch 0064 separates the C registration owner from references held by compiled
programs. Each connection retains its registrations. Successful replacement or
removal retires the old user data immediately; an executing callback keeps its
own reference until it returns. No ownership lock is held across a callback or
destructor. Retired compiled contexts refuse execution instead of using released
data. The core's active-root check rejects reentrant replacement before the
statement has returned its first row.

The C step entry point resets a statement whose preceding result was
`SQLITE_DONE`, then performs the caller's new execution. Reset/finalize retain
their cleanup behavior and do not execute unread rows or retry a busy write.
Automatic restart after other terminal errors remains open.

The frontend tree is `5a2770e1417158c5019f99277ba5c6361196d81c`.
The exact original C executable passes all 33 observations. The shared consumer
version and the preceding 75 observations also match SQLite. Default C 11,
provider one and Mako ownership four cases pass, as do strict Mako C binding
Clippy and C11 consumer syntax checks. The unchanged randomized oracle passes
64 scenarios with seed `0xDEC0DE` against the pinned SQLite library.

The first qualification driver passed the new 33 controls, then stopped on a
misspelled historical evidence filename. The corrected driver verified all 988
source hashes before completing the checks. Both driver histories remain in
the build volume.

Evidence in `/build/logs`:

- `sql-capi-function-replacement-baseline-02.json` preserves the 33 observations
  and 12 original differences.
- `sql-capi-replacement-candidate-01.json` records the unchanged original
  executable passing against the corrected library.
- `sql-capi-replacement-driver-failed-01.json` preserves the driver error.
- `sql-capi-replacement-inputs-02.json` and
  `sql-capi-replacement-qualified-02.json` bind the completed checks to sources
  and archived artifacts.
- `sql-capi-pinned-oracle-qualified-04.json` records the randomized comparison.

These C checks use Turso's native storage profile. Native Mako execution remains
required on both engines. The Mako fixture now requires all 108 C observations.
After frontend qualification, its uncertain-commit case was also strengthened:
an already completed UPDATE must refuse another step before and after resolution
of the original Commit, and reopening must show exactly one update. That
test-only change passes in the subsequent native qualification below.

Scalar overloads, function flags, aggregate/window callbacks, other terminal
error restart behavior and the remaining SQLite C API inventory remain open.

Native qualification subsequently passes on both Mako engines. Each engine passes
all six fresh-process cases, the production C consumer with 108 exact pinned
SQLite observations, four Mako ownership tests, strict Clippy, the production
dependency check and C/C++ header checks. The source inputs and executable/library
archives are recorded in `sql-capi-replacement-native-qualified-01.json`.

# C failed-open handles

SQLite returns a closable diagnostic handle when an ordinary database open
fails. The earlier Turso C binding returned a null pointer for these failures,
so callers could not retrieve the opening error through the SQLite handle.
Three C cases reproduce this difference with a missing parent directory:
`sqlite3_open`, read-only `sqlite3_open_v2`, and read-write/create `open_v2`.
The programs use the official pinned SQLite 3.50.4 header and separate shared
libraries for SQLite and Turso.

Patch 0062 makes a handle's live connection optional. A failed handle owns the
SQLite error code and message, but no core database, I/O object or connection.
The external open provider returns structured errors with an optional owner.
Mako uses that owner to retain the original storage error and catalog authority.
No failed open creates a replacement runtime or SQL session. No persistent
operation falls back to local SQLite storage.

Preparing or executing on a failed handle returns SQLITE_MISUSE without replacing
the opening error. Preparation clears the statement output. Both close functions
release failed handles normally. A Mako error copied from the handle can retain
its original transaction identity and resolve it after the handle closes.
Resolution does not reactivate the handle or retry its SQL.

The frontend tree is `ba8083715c350cc6156db4b0941c1d5544333289`.
All three failed-open C cases match pinned SQLite, including error retention
after attempted execution. The existing 28 statement lifecycle, nine busy-write
cleanup and ten scalar observations still match. Eleven default C unit tests,
one external-provider case, four engine-free Mako ownership cases, and strict
Mako C binding Clippy pass. The ownership case drops the catalog registration,
clears the thread-local slot through another open, releases copied errors,
resolves through the remaining failed handle, then copies a new error and
resolves it after closing that handle. Backend assertions reject any new
ordinary KV session or a different resolution identity.
The unchanged upstream randomized C API oracle also passes all 64 scenarios
against the pinned SQLite shared library, with seed `0xDEC0DE`.

Evidence in the build volume:

- `sql-capi-failed-open-baseline-01.json` records the original three null handles.
- `sql-capi-failed-open-baseline-02.json` extends the same comparison to failed
  prepare/exec calls and diagnostic retention. All three SQLite cases pass;
  all three original Turso cases fail.
- `sql-capi-failed-open-inputs-02.json` records 984 source hashes and the frontend
  tree. The root and preceding C binding native candidates remain unchanged.
- `sql-capi-failed-open-qualified-02.json` records the passing C comparisons,
  ownership tests and Clippy. Executables, libraries and changed sources are
  preserved under `/build/artifacts/sql-capi-failed-open-02`.
- `sql-capi-pinned-oracle-qualified-02.json` records the 64 randomized scenarios
  and exact executable/library archives. These use native Turso storage.

The shared C cases are wired into the standalone production Mako C consumer.
Native execution on both Mako engines remains required after the frozen combined,
ATTACH and preceding C binding gates. This checkpoint does not close private/URI
opens, attachment configuration, the full C API inventory or recovery gates.

# VACUUM INTO destination I/O

The export destination now honors its URI `vfs=` selection. Unknown names fail,
including memory destinations. The nonempty-file check reads the selected
backend's storage before changing its schema or geometry. Database registry
lookup uses that backend's file identity, so a live host-file database cannot
override an explicitly selected in-memory destination with the same path.
The source remains a Mako logical transaction; this does not map authoritative
tables or indexes to a SQLite VFS.

A short initial database-page write previously panicked. Checked write
completions now report `ShortWrite` before invoking callbacks that clear dirty
state or publish WAL frames. The error reaches the waiting statement and its
completion group. Initial database pages, WAL headers, commit write batches and
WAL spill batches use the checked completion.

The production adapter's KV model supplies the source. A registered destination
provider wraps native file I/O and injects 24 failures: opening the database or
WAL, starting or completing writes, short writes, starting or completing syncs,
and WAL truncation failures. Separate occurrences cover initial page creation
and final checkpoint work. Each injected failure must fire, return an error,
preserve source rows and restore autocommit. The same connection then writes
another row and exports successfully to a fresh destination. Pinned SQLite
checks those successful files independently.

Additional controls cover unknown VFS names, nonempty backend files with no
host-file counterpart, a live unrelated host-file database, successful database
and WAL syncs, and deferred write completions. The deferred-completion control
passed before further production changes; it does not establish every async
I/O interleaving. A core control also confirms that an incomplete export
checkpoint returns BUSY and succeeds after its blocking reader releases the
snapshot. That control already passed and required no finalizer change.

The original four destination tests failed because VFS selection was ignored.
After selection was fixed, the fault matrix reproduced the short-write panic.
The host-file registry control independently failed before its lookup fix.
Qualification also retains a compilation failure from an incorrectly restored
formatting hunk and a test-helper lint failure. Neither is a passing result.

Cancellation during target index construction, callback reentry, broader async
failure interleavings and export capacity limits still require qualification.
The full SQL corpus, remaining SQLite application APIs and native recovery,
performance and packaging gates also remain open. The previous frozen native
recovery failures remain unresolved; fresh export checks do not replace them.

Patch 0139 reconstructs frontend tree `51126d1fdec2b1d624fdd1fb228d91cef037abb2`
at commit `f22c5bf656893fbfc3f57c6bb856669a523f57ae`. The qualified source
passes 40 adapter model tests, strict adapter Clippy, 257 frontend logical tests
and 1,902 core tests with nine existing ignores. All 15 existing export SQL
cases pass through the adapter model. Pinned SQLite passes its 12 applicable
cases with one existing skip; three separate unknown-VFS controls also pass.
Four native histories pass across RocksDB and Masstree in 17.31 seconds of test
execution, covering a concurrent writer, export after restart and cancellation
cleanup. The native build input audit confirms that the later model-only lint
correction is outside that executable.

Mainline `5f36c3724663a60540a3df29ffc55f6249da082b` was fetched and is already
an ancestor of the feature branch.
[vacuum-destination-io-logs.sha256](vacuum-destination-io-logs.sha256) records
the results, failures, source snapshots and patch reconstruction. Full SQLite
support is still incomplete.

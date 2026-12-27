# Cancellation during export index construction

`VACUUM INTO` now forwards the source connection's interrupt, progress handler
and original statement deadline to destination SQL helpers. Index sorters check
execution control between comparisons, including sorting spilled chunks and
merging them. Blocking statement helpers preserve `Interrupt` instead of
converting it to `Busy`. Authoritative rows remain in Mako logical storage.

The regression registers a collation, inserts 512 rows and requests cancellation
after the destination's first index comparison. Both a direct interrupt and a
progress-handler cancellation previously allowed 11,807 comparisons and returned
`Busy`. Both now stop after one comparison and return `Interrupt`, matching the
pinned SQLite controls. A progress handler that permits continuation completes
the export. Callback counts measure the cancellation boundary without relying
on elapsed time.

The production adapter uses the same fixture with the in-memory KV provider and
real Mako. Each case checks autocommit, unchanged source rows, schema version and
change count, then inserts another row and exports successfully. Pinned SQLite
checks the resulting file with a table scan. Its separate CLI process has no
registration for the fixture's custom collation. The earlier query allowed the
planner to select that index and failed in the verifier; the failed model run
and native history are retained. A separate test-setup failure armed the progress
handler before preparation and interrupted preparation instead of execution.

Core tests cover cancellation and expired deadlines during in-memory sorting,
cancellation during spill sorting and chunk merging, and forwarding the original
deadline. Failed comparisons retain owned records and heap entries. The existing
fallible comparison operations continue to handle cleanup.

This checkpoint does not establish callback reentry, every asynchronous failure
interleaving, or unlimited export capacity. Earlier native recovery failures
remain frozen and unresolved. Full SQLite API and SQL compatibility, UTF-16
database encoding, transaction and integrity limits, performance and packaging
remain open.

All 44 production-adapter model tests pass in 1.49 seconds after compilation.
The four focused cancellation/helper tests take 2.86 seconds with serial
execution. The affected frontend suites pass 257 logical-storage cases and
1,905 core cases, with nine existing core ignores. Strict owned adapter and
native-test lint pass. All six fresh native histories pass across RocksDB and
Masstree in 81.92 seconds of test execution. They use the same three cancellation
fixtures as the model. The older export SQL corpus result remains at patch 0139;
this checkpoint did not rerun that corpus or the broader native campaigns.

Mainline `5f36c3724663a60540a3df29ffc55f6249da082b` was fetched and is already
included. The evidence manifest retains the two failing cancellation regressions,
the verifier/setup failures, successful checks and source snapshots.

Patch 0140 reconstructs frontend tree `803a20377444f150905735948e2cd64e8215afa6`
at commit `341b869a5645ecf12f9e82a13d631190b3af574e`.
[vacuum-cancellation-logs.sha256](vacuum-cancellation-logs.sha256) records the qualification.
Full SQLite support remains incomplete.

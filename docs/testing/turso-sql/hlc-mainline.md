# Mainline HLC integration

This checkpoint integrates `origin/mako-dev` at
`d056dccf8f5f863959e38521fc27b55c351e068a` into the SQL branch based on
`f89196bf9`. The previous merged mainline was
`2991e626d82d9723db8754462be891f95d588bc7`.

Mako now carries full-width HLC timestamps and a separate epoch through SQL's
shared KV sessions, retained reads, prepared rows and recovery. Commit metadata
encodes as 20 bytes; native struct padding is not serialized. The private native
row ABI is version 7. Its row header is 152 bytes, including the publication and
pruning fields used by certified views. Both branches had independently used
ABI version 6 with different layouts, so the native archive was rebuilt.

Mainline's historical reads select the newest available committed version at or
below an HLC boundary. They remain relaxed reads; a late publication may change
a later result. SQL continues to use certified fixed views, all-owner capture,
original-attempt validation, reader claims and durable completion. Shared session
and runtime ownership remain in `mako-kv`. The Rocks facade delegates to them.
SQL sessions reject historical-read selection, and both client and participant
checks reject attempts to mix the two read modes. Native histories exercise
both orders and scoped and unscoped capture.

The wire version is 4. Mainline version 3 assigned historical-read tags that
collided with the SQL branch's certified-view tags. Versions 2 and 3 are rejected
before decoding. Existing SQL action tags remain in place; historical requests
use tags 20 and 21. Mainline's journal version 2 retains the SQL writer and
reader-exclusion record codecs. This development merge does not add readers for
obsolete Mako formats.

RocksDB keys may now be 1 MiB; native Masstree keys remain limited to 1 KiB.
The 32 MiB transaction and scan-collection budgets are unchanged. A retained-scan
fixture first exceeded the transaction budget after inheriting the larger key
constant. Its corrected setup seeds bounded batches and tests each engine's
maximum key size. That exposed a production bug: normalizing inclusive upper or
exclusive lower bounds adds a NUL byte, but the Rocks transaction scan rejected
that extra byte. Range boundaries now allow the sentinel byte while stored-key
limits stay unchanged. Direct storage and distributed retained-scan regressions
cover forward, reverse and exclusive continuation. The request-codec fixture
also covers full-size bounds and uses a heap buffer for the larger envelope.

## Qualification

The task build root is `/var/tmp/mako-turso-sql-build`, mounted as `/build` in
the development container. Failed logs and data fixtures remain available.

- Native ABI compilation, all-target integration type checks and Turso patch
  verification pass. The fifteen-patch Turso tree remains
  `66354d8e671c4df181a9a5a999046746311f2568`.
- The focused protocol suite passes 44 cases. All 73 Masstree component and
  adapter cases pass in fresh processes, as do four ownership doctests.
- Runtime qualification passes 154 cases, another 60 cases with the native and
  replication compatibility features, and the added participant mixed-mode
  history. The shared KV error-mapping library passes five cases. The Rocks
  facade passes all 63 cases, including native fixtures and optional Masstree.
- The final isolated Rocks transaction suite passes 40 cases. Seven model and
  adapter cases pass. One earlier replay fixture reused a timestamp with a
  different value; it now replays the original value. The independent corruption
  test still rejects conflicting values at the same timestamp.
- The SQL run `20261130T012419-yXITsF` passes 66 native SQL histories on RocksDB and six
  SQLite differential cases, then stops at the initial oversized-key fixture.
  After the boundary correction, all 69 linked KV histories pass on RocksDB in
  `logs/sql-hlc-merge-kv-02.log`, and strict SQL Clippy passes.
- CLI run `20261130T014200-OkUz46` passes one unit case, 11 process histories
  with test hooks, ten production histories, strict Clippy and the production
  dependency check. Storage run `20261130T014317-DI2l6r` passes 23 tests and
  strict Clippy.
- Shared core and datatype checks pass 493 cases and 72 doctests with all
  features. The full-size request codec regression also passes independently.

Strict Clippy passes for all nine affected core/runtime/storage packages.
The isolated Masstree dependency audit compiles seven packages without the
application, RocksDB, SRPC or Raft. The native source audit passes for 16 storage
sources. The bounded upper gate passes all 114 stages in 202.204 seconds with
32 logical CPUs. Its separate bootstrap took 59.009 seconds and is not counted
as qualification. The passing report is
`mako-upper/upper/runs/20261130T014852-kpdo3go_/report.json` under the build root.

Source remains fixed during each qualification run. Early native, runtime,
facade and SQL runs preceded the additional range-boundary correction; the
later storage, linked-KV and CLI checks include it. The 4,827-input manifest
`logs/sql-hlc-merge-tail-inputs-01.json` was recorded before those later checks.
Subsequent test-only changes remove two identity operations and enlarge the
request-codec fixture. No manifest is evidence that earlier runs used a later
source tree. The upper gate records its own exact source inputs, which still match the
final production and test sources. The [artifact manifest](hlc-mainline-logs.sha256)
records successful and failed runs, source hashes, failed fixture hashes and the
native archive. The final input manifest is a checkpoint, not a claim that all
earlier runs used that exact tree.

The source audit connects the historical/certified-mode guards to their runtime
implementations. It does not prove HLC history semantics. Native histories and
storage tests provide that integration evidence.

## Remaining SQL work

This merge does not close the two-engine SQL gate. The preceding
[Masstree checkpoint](masstree-read-view.md) still has an unrelated-key absence
conflict and snapshot bookkeeping contention. Fix those next, then complete
both-engine SQL, recovery, sanitizer and compatibility qualification under the
[implementation plan](../../plans/turso-sql.md).

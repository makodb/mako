# Exact missing-key validation on Masstree

This change fixes the two-shard history where independent staged writers insert
separate keys and the second writer aborts after the first insertion changes a
shared leaf stamp. Ordinary missing-point reads now validate the exact key.
Range scans still validate leaf stamps and reject inserted phantoms.

The adapter registers a second STO resource binding for the same native table.
It records a predicate containing the key and a retained native worker lease.
There is no second read set, value index or placeholder row for a missing read.
Native revalidation accepts a still-missing key or an unpublished row with its
initial version. It rejects foreign locks, committed insertions and insert/delete
ABA histories. The normal predicate callback has the owner needed to accept a
later insertion by the same transaction. The row adapter retains its existing
no-predicate direct commit capability.

Worker leases preserve native attachment ownership until transaction cleanup.
They hold no RCU interval and cannot move between threads. Dropping the original
worker does not allow reattachment until its last lease is gone. Native buffers,
rows and physical versions remain owned by C++.

The change is based on `9c2a31dfa`, which already includes mainline `d056dccf8`.
STO, the native row ABI, wire/journal formats and the fifteen-patch Turso source
are unchanged.

Maximum-length scan bounds also retain binary ordering. Canonical Mako ranges
append a NUL byte to inclusive upper and exclusive lower keys. For a boundary
one byte longer than the native key limit, the row adapter uses the equivalent
native bound on its maximum-length prefix. No stored key can extend that
prefix. Forward/reverse, inclusive/exclusive and binary-prefix cases pass, as do
the unchanged distributed maximum-key paging histories. Stored-key limits and
the native engine ABI remain unchanged.

One earlier KV characterization assumed Rocks' local snapshot behavior for
ordinary scans. A frozen `9c2a31dfa` probe confirms that Masstree instead rejects
a changed lookahead row during the next scan, before final commit validation.
The legacy test now asserts each engine's exact behavior. A separate new test
requires both engines' explicit retained views to preserve old pages and exclude
later inserts through successful read-only commit. Both cases pass on both
engines; SQL's stronger read contract is unchanged.

## Qualification

Results and source identity are recorded in the task build root,
`/var/tmp/mako-turso-sql-build`, mounted as `/build` in the container.

- Seven focused missing-point histories and one independent engine lease case
  pass. They cover both ordered and record-local versions, unrelated leaf splits,
  no allocation for absent reads, aborted allocation, later own insertion,
  heterogeneous commit, foreign pending/publication/ABA conflicts, retained
  reads, worker lifetime and range phantoms.
- The final engine/adapter run passes all 105 cases against the complete
  implementation, including the boundary correction.
- The original two-shard staged-writer oracle passes unchanged.
- Nine ownership compile-fail doctests and strict Clippy for the four affected
  engine, adapter and runtime storage packages pass.
- The final UBSan run passes 98 engine and adapter cases. Its audit verifies instrumentation
  for all 16 repository native sources. Stable Rust itself is not UBSan
  instrumented. The initial audit incorrectly included an external libc++ module;
  the corrected audit checks the complete repository inventory.

- Masstree SQL run `20261130T020525-tfC4ro` passes 66 native histories and
  six SQLite differential cases. The complete inventory of 70 shared-KV cases
  passes across the recorded initial, focused and resumed runs. Strict SQL
  Clippy passes.
- CLI run `20261130T022117-Aaw4ta` passes one unit case, 11 process histories
  with hooks, ten production histories, strict Clippy and the production
  dependency check. The isolated Masstree audit compiles seven packages without
  the application, RocksDB, SRPC or Raft.

The [artifact manifest](masstree-point-validation-logs.sha256) records 262 files.
The implementation tree is `060e87d1a0d87ba6bc5d5c8509be9030a3a4f66d`.
The implementation tree and source patch are saved before the final qualification.
The 66 SQL histories and six differential cases ran before the scan-boundary
correction. The final native tests and targeted maximum-key KV histories cover
that correction. KV coverage is the recorded union of the initial and resumed
runs; the failed runs are not reported as complete gate passes.

The first negative runs reproduce attachment loss and the unrelated-insertion
conflict. An intermediate same-adapter predicate design is rejected by the
compiler because direct commit requires `NoPredicate`. The final second binding
preserves that contract. Failed logs remain in the artifact manifest.

## Remaining work

This closes the distinct-key absence failure, not the complete two-engine SQL
gate. Snapshot writer bookkeeping still has the measured contention described
in the [retained-view checkpoint](masstree-read-view.md). The next change removes
that mutex from ordinary row writes, preserves capture/retention/fencing rules,
and compares the result against a frozen post-HLC build. Distributed recovery,
broader SQL compatibility and the full sanitizer campaigns remain in the plan.

The subsequent [writer-counter checkpoint](masstree-writer-lanes.md) removes
that mutex, records the matched comparison and passes complete Masstree SQL,
KV and CLI runs plus focused ASan qualification.

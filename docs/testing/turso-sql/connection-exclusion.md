# Durable SQL connection exclusion

SQL transactions can now exclude idle WAL connections as well as active
readers. The stronger request first acquires the actual-reader gate, then
uses a separate connection registry under the same admission lock. Its
reserved writer, scope and original attempt remain fixed across retries.
Pending or capacity replies retain acquired ownership until explicit cleanup.

A completed connection can start a fresh certified transaction through
`ConnectionLease::begin_session` and `StagedSession::begin_connection`. The
transaction binds the original connection IDs before any access or admission.
Only that completed connection is exempt from its connection gate. The new
transaction uses the connection's own runtime. A different scope or owner set
fails without replacing the source or invalidating an otherwise valid
connection. The new transaction reads fresh data; the connection itself owns
no data snapshot or coordinator lane.

Wire version 6 adds the connection-exclusion action and typed reply. Journal
version 2 adds a prepare record and participant tag for both exclusions.
Existing record encodings retain their bytes. Frozen readers from the prior
format reject the new tags, and the current decoder requires connection
exclusion to include actual-reader exclusion and a reserved writer.

Prepare validates both gate identities and granted states before freezing
ownership. A failure after partial freezing fences admission. Recovery restores
both gates before reopening admission and checks retained participants against
their saved metadata. Completion preserves both exclusions through physical
installation or undo. Prepared gates do not expire with idle connection leases.
The generic exclusion proofs apply to each registry independently; the native
composition of the registries is tested and remains a trusted boundary.

The focused protocol tests cover all-owner requests, partial replies, capacity
precedence, malformed metadata and compatibility with the earlier format.
Native histories cover prepare failures, replay, checkpoint/reopen, empty and
nonempty redo, lost decisions and replies, physical completion, and reuse of
the original transaction identity. Shared-KV histories also cover savepoint
undo, a 35-second idle interval, operation after backend-handle drop, disjoint
namespaces, and source lifetime through terminal completion.

The full upper gate passes all 116 stages in 216.464 seconds.
The runtime passes its 131-case native inventory plus two added binding and
capacity histories. The focused protocol run passes 37 cases. Each storage
engine passes all 83 shared-KV histories, 78 SQL histories and six differential
cases. Each CLI run passes its error unit test, 11 hook-enabled process cases
and 10 production process cases. Strict runtime/KV and SQL/CLI Clippy checks
pass. The engine-free package checks pass 62 tests and one compile-fail doctest;
the native shared-KV unit checks pass seven cases.

Qualification uses implementation tree
`b1da966eb28b0908d276a02d97192e3c3c494570` over `bddc8b5ff`.
The [artifact manifest](connection-exclusion-logs.sha256) retains the frozen
source inputs, source patch, commands, proof report, passing logs and earlier
failed controls under `/var/tmp/mako-turso-sql-build`. Source hashes remained
unchanged throughout the final broad run. Runtime production code was also
unchanged between the full inventory and the two added histories.

Frontend runtime journal-mode switching remains the next step. This checkpoint
does not establish SQL lease behavior through Raft failover or complete the
distributed SQL recovery gate. Physical storage and Turso's 17-patch source
tree are unchanged, so their core/model/corpus and sanitizer campaigns were
not repeated here.

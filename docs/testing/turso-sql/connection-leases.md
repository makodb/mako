# SQL connection membership

Mako now exports a SQL connection lease from a certified scoped transaction.
The lease activates only after every original participant confirms completion.
It retains membership on those original owners between transactions, without a
data snapshot, epoch pin, worker lane or active log permit. Duplicate exports
share the same ownership. An expired lease or unconfirmed terminal reply cannot
be reactivated by resolving the old transaction later.

Connection membership has its own registry, identity type and 128-handle limit.
The 30-second server lease and existing maintenance worker bound abandoned
ownership. A separate registry under the writer admission mutex tracks logical
membership. Recovery fences old handles and waits for borrowed claims to drain.
The captured log authority checks the original owner, replica group and term
without retaining the source transaction's admission permit. LocalLog also has
a term despite having no replica group; a native regression caught and corrected
an initial assumption that coupled those fields.

Wire version 5 adds connection export, check, renew and close messages. Fixed
byte fixtures reject version 4 and preserve the existing message tags. Connection
handles have no data-read operation and cannot be substituted for retained
read-view handles. The journal format remains unchanged in this checkpoint.

The engine-free upper gate passes 114 stages in 210.577 seconds, including
272 STO, 63 workspace and 30 sharding tests. All 116 runtime histories pass
with RocksDB, and nine wire compatibility cases pass. Each engine passes 77
shared KV histories, 78 native SQL histories and six SQLite differential cases.
The CLI checks pass one error unit test, 11 process histories with failure hooks
and 10 production process histories per engine. Strict runtime, KV, SQL and CLI
Clippy checks pass. All frozen implementation source hashes remain unchanged.

Qualification uses implementation tree
`11a0e96ca6d376d6add1fe65cc1df4bb594648e7` over `a1995ba4d`, with unchanged Turso
tree `5f47ebea99ce881458d969cfaf535245b60d621c`. The
[artifact manifest](connection-leases-logs.sha256) records 168 files containing
source inputs, logs, commands and the retained failing LocalLog fixture under
`/var/tmp/mako-turso-sql-build`. Earlier upper-gate failures are preserved. They
identified stale Masstree source-audit mappings and wire-version fixtures, both
corrected before the passing qualification.

The new SQLite 3.50.4 transition oracle asserts 68 histories in eight groups. It
records transaction-state restrictions, suspended result-row lifetime, undo,
cached mode and idle WAL membership. These are reference behaviors for the next
implementation. Mako still rejects runtime WAL/rollback switches.

Connection exclusion remains open. The next change
must bind exact completed connection sources to exclusion and persist both
reader and connection gates with the prepared transaction. Turso's journal-mode
callback and schema probes then need to preserve SQLite's distinction between
cached mode, durable policy and engaged WAL membership. Native tests cover
two-process LocalLog requests and simulated replicated authority loss; they do
not establish Raft failover correctness for the new leases. Frontend core/model
and corpus tests, physical engine sanitizer campaigns and full distributed SQL
recovery qualification were not repeated here.

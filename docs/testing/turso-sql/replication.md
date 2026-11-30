# SQL replication and original outcome recovery

Four SQL histories now run against three separate application/replica processes
on both RocksDB and Masstree. Each process uses the shared `RuntimeBackend`
directly. The fixture has one logical data owner with a three-member Raft group.
It does not yet qualify transactions across multiple data owners.

- Acknowledged rows, a unique index and catalog changes survive leader death.
  The replacement leader accepts a new write, and the restarted replica catches
  up to the committed prefix.
- A leader dies with a journal-header transition suspended at its result row,
  joined private rows and private schema. The successor retains the earlier
  header and committed data without publishing those private effects.
- A committed header/row/schema transaction loses its reply. The original SQL
  connection remains fenced. After leader replacement, resolving the same
  transaction ID twice returns Commit without replaying the SQL body. Fresh
  writes do not change that original outcome.
- An idle WAL connection stays alive on an isolated former leader. Queries
  during isolation return no rows and capture no replacement transaction.
  After the node observes the new term and catches up, repeated SQL and PRAGMA
  requests remain fenced with the original connection source ID. A fresh
  serving connection sees all acknowledged rows.

The partition history initially made an incorrect assertion: it required the
completed connection source ID on the first failed query during isolation.
The old node can still observe its old local term. A fresh data transaction
then fails quorum admission with `TryAgain`/`SQLITE_BUSY` before a transaction
body or session starts, so that failure has no new outcome ID. Once the new
term is observed, the original connection membership fails permanently with
its source ID. Both failed fixtures and the corrected passing history are
preserved. No production authority or lease behavior changed in this checkpoint.
The only runtime additions expose existing Raft isolation under `test-hooks`.

One local SQL test adds three histories joining a header transition, rows and
schema through commit, rollback and interruption. The SQLite 3.50.4 oracle
confirms the same outcomes. Its transition inventory now has 99 histories in
12 passing groups.

Both engines pass the local test, all five replication target cases including
the child-process entry point, and all three production cases with test hooks
disabled. Strict SQL Clippy passes in both configurations. Runtime/shared-KV
hook-enabled Clippy also passes, and production dependency graphs exclude
`test-hooks`. CI's adapter stage includes the replication target.

The frozen implementation tree is
`6adcc4a35420efa4daf46c9173da5ee1bb823bd8` over
`322772434ec2c7fd7c671ee7560253ea2c83ea78`. Turso remains at patched tree
`031524f8981e909bab945e17e7641671f697f5a8`, with 19 patches over upstream
`a574b02af3fd637a620b62525c6b62250c887654`. Final source hashes match the
qualification inputs. The [63-artifact manifest](replication-logs.sha256)
records inputs, source copies, commands, results and failed-fixture hashes
under `/var/tmp/mako-turso-sql-build`.

The preceding [journal-options qualification](journal-options.md) covers the
full SQL/KV/CLI, upper and Turso model/core/corpus runs. Those gates were not
repeated for these test-only changes. Multi-owner SQL transactions and range
migration are next. Prepared crash points, active cursor partitions,
distributed cancellation, complete compatibility and sanitizer qualification
remain open.

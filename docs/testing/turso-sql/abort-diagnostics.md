# SQL qualification and abort diagnostics

The combined gate at `f8c302867` passed 93 RocksDB SQL histories, then
`journal_options::sql_journal_requests_match_sqlite_from_delete` returned Busy
while preparing SQL. Its exact archived executable passed the same history in
58.98 seconds. The original failure remains unexplained. Replication,
distributed, differential, KV, strict SQL Clippy and Masstree were not reached.
The attachment corpus queue stopped before compiling or running any cases.

Diagnostic output now identifies the SQL text, the storage error, and the
journal matrix entry. The first diagnostic build passed DELETE and OFF, then
WAL failed while opening a connection with `Conflict: transaction aborted by
coordinator`. A second build temporarily logged the full completion result.
WAL passed, but DELETE failed while preparing `SELECT sum(v) FROM t` after a
local participant completion exceeded its ten-second deadline. Commit was
already saved. SQL correctly reported UnknownCommit with the original
transaction ID; that operation cannot be treated as an aborted attempt or
replayed on the failed connection. These observations do not identify the
cause of the first Busy result, or explain the participant scheduling delay.

The investigation exposed a separate diagnostic defect. A confirmed Abort
could discard a transport or storage error and report only the generic conflict
message. The runtime now keeps the original code and message in that conflict's
text. The returned conflict classification and all decision, acknowledgement,
cleanup and fencing rules are unchanged. The temporary completion logger is
removed.

A deterministic native test loses a prepare acknowledgement after the
participant saves its intent. It allows Abort to finish, verifies both journal
outcomes and released claims, then commits a new transaction that sees none of
the aborted write. Its final assertion reproduced the missing error detail.
The corrected test passes with RocksDB and Masstree. Six existing histories also
pass, covering unavailable aborts, partial completion, retained exclusions and
original-ID resolution. Strict runtime Clippy passes for both feature sets.
These eight histories qualify error-cause retention, not journal-matrix
reliability or complete SQLite support.

Evidence under `/build/logs`:

- `sql-combined-capacity-rocksdb-failed-01.json` preserves the original run and
  all five executables archived before testing.
- `sql-capacity-journal-replay-01.json` records the unchanged executable replay.
- `sql-journal-diagnostic-01.json` and `sql-journal-diagnostic-02.json` preserve
  the later matrix results, executable archives and source hashes.
- `sql-abort-cause-baseline-01.json` preserves the deterministic failed control.
- `sql-abort-cause-qualified-01.json` binds the eight passing histories, both
  strict Clippy checks and 955 frozen inputs.

The host artifact root is `/var/tmp/mako-turso-sql-build`. Native suites remain
serial, and operation and test deadlines are unchanged. Next, rerun the journal
matrices with the permanent diagnostics, investigate any recurrence, then finish
the combined SQL and attachment corpus gates. The C API bridge and remaining
compatibility, recovery, sanitizer and performance work are still required.

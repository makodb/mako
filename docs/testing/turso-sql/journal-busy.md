# Journal changes through the SQLite C API

The C test runs the same source against SQLite 3.50.4 and the public
Mako adapter. In a prepared build container, run

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures journal-transitions
```

For native testing, use the native build environment for each engine and
run `bash ci/sql.sh native-c-fixtures --suite journal-transitions`.
The [fixture](../../../sql/mako-sql-capi/tests/c_journal_transitions.c)
lives with the adapter. The fixture builder resolves specs with
`"source": "adapter"` under the adapter tests directory. Existing specs
default to the pinned frontend's C tests. Both executables use the same
captured source.

## Busy statements

A refused journal change returned the right SQLite error code, but the
statement still appeared busy. The first comparison failed eight of
14 cases. Adding callback counts, direct step retry, writer conflicts
and a handler requesting one retry exposed 12 failures in 18 cases.

| Peer condition | DELETE to WAL | WAL to DELETE |
| --- | --- | --- |
| Open only | Succeeds | Succeeds |
| Prepared or completed read | Succeeds | Busy without callback |
| Active table reader | Busy handler can retry | Busy without callback |
| Reserved writer | Busy without callback | Busy without callback |

Patch 0190 makes the refusal terminal once the handler declines or no
handler applies. The adapter tells Turso when a rollback writer obtained
a reservation and is waiting for readers. A waiting writer can use the
connection's busy handler. A refused statement reports
`sqlite3_stmt_busy() == 0` and retains the failure for `sqlite3_reset()`.
Both explicit reset and a subsequent direct step can restart the change.

The comparisons also check active and idle peers, a deferred
`sqlite3_close_v2()` while a prepared statement or cursor survives, the
transaction state at the result row, the final mode on a fresh connection
and the sum of the stored values.

| Check at patch 0190 | Result |
| --- | --- |
| Turso core | 1,906 passed, nine ignored |
| Logical storage | 266 passed |
| Adapter and C components | 160 passed |
| Model C comparisons with rollback publication controls | 33 cases, 298 observations matched |
| Native C comparisons | 18 cases, 98 observations matched per engine |
| Native journal and alias histories | 34 passed per engine |

The [first manifest](journal-busy-logs.sha256) includes the unsuccessful
runs and strict Clippy results for the owned adapter and model code.
It also captures a follow-up probe. Releasing the blocking reader in the
handler allowed a successful retry. Starting a third reader before that
release returned success on Mako and SQLITE_BUSY on SQLite. The original
implementation had already rolled back the candidate when it invoked the
handler. Keeping the same reservation across retries requires explicit
ownership and cancellation in the VM.

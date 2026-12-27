# Application data on a SQLite connection

Turso patch 0172 implements `sqlite3_set_clientdata` and
`sqlite3_get_clientdata`. The verified patch series produced tree
`b48569dd461abec4438023df5a48d595fbf456e9` at commit
`7bd6e89538f7571cc1cc8c3c01c9044e2dae81a1`.

Each connection owns a list of application pointers keyed by copied
name bytes. Rollback leaves these entries alone. A replacement callback
can still read its old value. During close, SQLite traces the connection
first and removes each entry before calling its destructor. The binding
releases its inner mutex for callbacks, allowing lookups from inside a
destructor. A busy close leaves all entries in place. An accepted
`sqlite3_close_v2` releases them immediately, even while a statement
keeps the connection alive.

## Evidence

The old model library could not link the new fixture. SQLite 3.50.4 and
the new binding agreed on 14 observations in four cases covering name
ownership, replacement, erasure, isolation, busy close and deferred
close. The registered `client-data` suite runs through the same fixture
driver as the tracing and transaction cases. The installed builds gave
the following totals including controls.

| Provider | Cases | SQLite observations matched |
| --- | ---: | ---: |
| Shared KV model | 95 | 1,403 |
| Masstree | 59 | 1,066 |
| RocksDB | 59 | 1,066 |

A separate draft run covered 63 related cases and 9,770 observations.
All 23 binding and 156 SQL component tests passed, along with Clippy,
C11 and C++17 signature checks and both native utility runs.
The [symbol inventory](c-api-symbols.md) records 171 matching function
declarations and exports on both engines. The [manifest](client-data-logs.sha256)
covers the builds, comparison histories and source checks.

Name or entry allocation failure returns `SQLITE_NOMEM` and invokes
the supplied destructor. This checkpoint did not inject allocator failures
or exercise recursive attempts to close a connection from a destructor.

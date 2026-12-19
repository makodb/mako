# Connection controls and EXPLAIN mode

Patch 0169 supplies three C entry points in the Mako library. It uses
Turso commit `f659c3358be0e82f4ce4faa55afec52c9e87f105` and the verified tree
`b6037b04ef86e0aa22888484dc8be085bccc1742`.

| Function | Behavior covered by the SQLite 3.50.4 comparison |
| --- | --- |
| `sqlite3_set_last_insert_rowid` | Full signed range, ignored and failed inserts, rollback, automatic rowid allocation and the SQL getter |
| `sqlite3_stmt_isexplain` | Normal SQL, EXPLAIN and EXPLAIN QUERY PLAN before stepping, during execution, after reset and across schema change |
| `sqlite3_wal_autocheckpoint` | Connection setting shared with the pragma, rollback, negative values, zero and the largest positive C int |

The C statement holds its query mode outside the running VM so a trace
callback can inspect the statement. The checkpoint setter uses the same
connection threshold as the pragma. A Mako catalog generates no SQLite
WAL frames. Its durability and recovery still belong to Mako.

The new fixture ran against SQLite and failed to link with the previous
Mako model library. The new library matched all 18 observations. Both
headers accepted strict C11 and C++17 consumers. The
[symbol inventory](c-api-symbols.md) flags the existing difference in the
underlying type of `sqlite3_int64` on the rowid setter despite identical
written prototypes.

## Qualification

The installed library checks include the three new cases, tracing,
database names and transaction states. The KV model also ran additional
callback and schema-change cases.

| Provider | Cases | Matching observations |
| --- | ---: | ---: |
| Shared KV model | 89 | 1,203 |
| Masstree | 43 | 788 |
| RocksDB | 43 | 788 |

The 23 binding tests and 156 SQL component tests passed. The binding
library, SQL components and KV model passed targeted strict Clippy
checks. The fixture lists agree on 1,102 available modes. This checkpoint
ran the selections above. The [manifest](connection-controls-logs.sha256)
covers the failed link, reference comparisons, installed libraries,
native controllers and export inventory.

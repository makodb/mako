# Result column metadata

Patch 0158 extends the statement snapshot with the database and column
from Turso's existing origin resolver. It resolves each result column once.
The C binding stores NUL-terminated UTF-8 and aligned native UTF-16 strings
on demand. Recompiling after a schema change publishes a new snapshot
before invoking application callbacks.

* `sqlite3_column_database_name` and `sqlite3_column_origin_name` return
  the original source names in UTF-8.
* `sqlite3_column_name16`, `sqlite3_column_decltype16`,
  `sqlite3_column_database_name16`, `sqlite3_column_table_name16` and
  `sqlite3_column_origin_name16` return the corresponding UTF-16 strings.

## Comparison with SQLite 3.50.4

| Selection | Cases | Matching observations |
| --- | ---: | ---: |
| KV model | 16 | 643 |
| RocksDB | 8 | 228 |
| Masstree | 8 | 228 |

The native selections cover all six `metadata` modes and both
`scalar-origin` modes. The tests inspect empty identifiers, supplementary
Unicode characters, expressions, repeated pointer access, callback reads
during automatic reprepare and 170 scalar subquery cases. The model adds
metadata length limits, schema history, EXPLAIN output and trace callback
checks. The comparison uses [build_capi_fixtures.py](../../../scripts/sql/build_capi_fixtures.py)
with `--suite metadata --suite scalar-origin` and the
[native controller](../../../scripts/sql/run_capi_fixtures.py).

The [manifest](column-metadata-logs.sha256) retains the missing symbol
link errors and the first header probe's duplicate local declarations.
After renaming the probe variables, both headers passed strict C11 and
C++17 checks. All seven new declarations match the
[reference inventory](c-api-symbols.md). The two fixture lists agree
on 1,073 modes. Full SQLite compatibility remains open.

Turso passed 1,905 core tests with nine existing ignores, 259 selected
logical storage tests, 23 standalone binding tests and four selected provider
and image tests. The SQL workspace passed 153 component tests. Strict lint
passed for the C binding and the owned SQL and KV targets. Injecting a failed
UTF-16 allocation returned NULL and preserved the UTF-8 pointer and database
diagnostic. Retrying produced the expected name.

The frontend commit is `043d753403846c53dcb3a7846a62aeb706445a56`.
Replay of the maintained series produced tree
`6f4555c4a139b57028c8217962d062dc8c5439c4`.

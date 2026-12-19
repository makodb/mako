# Legacy preparation and statement expiration

Patch 0178 adds `sqlite3_prepare`, `sqlite3_prepare16` and `sqlite3_expired`.
The pinned series reconstructs commit `7ee41314cd402bda526d7564acb63e4be5008b51`,
tree `3f95170232b2486e3ae2b3d860d947b4948d9410`.
The [patch](../../../dependencies/turso/0178-implement-legacy-statement-preparation.patch)
changes the C binding and header, Turso statement execution, the callback
metadata view, function registration and invalidation during index, PRAGMA
and TEMP operations. The legacy and modern calls use the same Mako adapter for registered databases.

## What applications can observe

The legacy APIs expose SQL through `sqlite3_sql` and
`sqlite3_expanded_sql`. They preserve byte bounds and tail positions,
including a UTF-16 surrogate pair. Switching the statement to another
EXPLAIN mode fails. When execution fails, step can report
`SQLITE_ERROR` while reset or finalize returns a more specific error.
With extended codes enabled a duplicate value reports 1 at step and
2067 at reset. Callback failures are terminal for that attempt, even when
the callback requests `SQLITE_BUSY` or `SQLITE_SCHEMA`.

The fixture covers two different kinds of invalidation.

- After ALTER TABLE a legacy query detects the changed cookie during
  execution. Step reports 1 and the statement becomes expired. Reset
  returns 17. A failed write inside an explicit transaction leaves the
  transaction usable and the prior insert survives commit.
- CREATE INDEX can expire the query before it starts. A legacy step
  returns 1 without running the VM. Reset returns 17 while preserving the
  previous connection diagnostic. A modern statement can recompile.

`sqlite3_expired` reads a separately published view so a callback can
inspect its own statement without borrowing the executing VM. First
registration of an unrelated function leaves prepared statements usable.
Replacing an existing definition expires them. TEMP header changes expire
sibling statements and exempt the statement performing the catalog update.
Header reads such as `PRAGMA user_version` remain reusable.

## Comparison with SQLite 3.50.4

The previous model library failed to link the consumer. The initial draft
matched 121 observations on a registered database. Two direct in-memory
probes caught six differences. The private connection lost the extended
constraint code, and four invalidation cases differed. The second draft
still expired the TEMP creator and a completed user-version reader. All
75 direct probe lines and all 143 observations in the seven expanded
fixture cases matched after correction. Another direct probe matched
320 lines for 32 callback result codes with extended errors off and on.
The UTF-16 allocation failure test checks the output pointer, untouched
tail, absence of a leaked statement and successful retry through the same
entry point for legacy, v2 and v3.

| Installed library and scope | Cases passed | Matched observations |
| --- | ---: | ---: |
| KV model with schema, limits, callback, encoding and error controls | 147 | 5,737 |
| Same KV model with trigger, BLOB and ALTER controls | 159 | 1,502 |
| RocksDB native library | 46 | 903 |
| Masstree native library | 46 | 903 |

The new native fixture uses registered database paths. Some existing
controls open private in-memory databases. Run the focused model tests
inside the prepared build container with

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures legacy-prepare prepare16 prepare16-bounds
```

The C binding passed 23 tests, the SQL components passed 156 and the
core suite passed 1,906 with nine ignored. Strict Clippy passed for the
binding and the tested owned targets. The frontend dependencies still
emit warnings. Each engine passed 33 utility checks including C11 and
C++17 function pointer checks. The [symbol inventory](c-api-symbols.md)
reports 191 shared functions with matching declarations on this target.

The [artifact hashes](legacy-prepare-logs.sha256) cover the initial
failures and corrected runs, test inputs and outputs, patch verification,
binary identities, native histories and inventory. The corresponding
`sql-legacyprep-*` command records contain the commands, environment and
guarded source hashes. The separate `probe-04` reference run records
17 error-position examples for the next checkpoint.

These tests do not cover every invalidation source. Parameter-sensitive
planning, externally changed schemas during active reads, all attached
database paths, allocator failure outside conversion and full distributed
qualification remain open.

# Logical storage dispatch checkpoint

Phase 1d closes unmapped native-storage entry points on logical connections.
Ordinary SQL continues through backend sessions. Unsupported operations return
errors before native storage effects; their full implementations remain in
the compatibility plan.

The change is tracked as
[`0004-reject-unmapped-native-storage-for-logical-connections.patch`](../../../dependencies/turso/0004-reject-unmapped-native-storage-for-logical-connections.patch).
The four-patch series produces Turso tree
`5e7e38fc646c580a8db52d5da16225478400082e`.
Patch SHA-256: `1916f928449b3ab6ec362f9d6615b2d85c3dd23c39ef61a6fd8775afb593e51c`.

## Behavior

The regression first demonstrated successful TEMP table creation, WAL
checkpoint and page count operations against the local native execution
context. These successes did not describe the logical store. They now return
explicit errors. ATTACH, reserved transaction modes, physical maintenance,
raw WAL/frame access, external restore, incremental blob access, sqlite_dbpage,
specialized index methods and virtual table writes have the same guard.

The main pager also rejects native header/page reads, allocation, tree creation,
dirtying, flushing and commits. This catches a missed higher-level dispatch.
Local ephemeral pagers retain their existing behavior. Closing a logical
connection cleans up its backend session and does not flush user rows through
the native pager.

The [extraction audit](storage-boundary.md) records each operation family and
the native/backend contract decision. Native WAL/MVCC storage keeps its existing
state machines and fast paths; the logical Session trait covers transactional
record storage. This avoids adding a second native transaction implementation.
Both paths retain the common logical cursor operations.

## Validation

Tests use the container and toolchain in [baseline.md](baseline.md). Commands:

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh model
SQL_BUILD_DIR=/build bash ci/sql.sh core
SQL_BUILD_DIR=/build bash ci/sql.sh conformance
```

The model suite has 18 tests. New coverage checks rejection of unmapped SQL
and public storage APIs, including malformed raw frame input before it reaches
the native parser. It also checks successful close/reopen after those errors.
A schema test builds an index over existing records, adds a defaulted column,
renames the table, checks indexed order and default values, drops the index,
clears the table with the correct change count, drops the table and reopens.
Only the catalog tree remains. Read-only JSON virtual tables and table-info
queries still work.

| Check | Result |
| --- | --- |
| Model integration suite | 18 passed, no failures |
| Native core suite | 1,870 passed, nine ignored, no failures |
| Upstream SQL corpus | 23,360 passed, 873 skipped, no failures; 98.78 seconds |
| Formatting | All nine changed Turso files pass rustfmt |
| Fresh source replay | Four-patch series applies and verifies in `/build/turso-replay-1d` |

All suites used the final patched tree above. Corpus selection and exclusions
match the baseline. Raw logs remain under `/var/tmp/mako-turso-sql-build` on
the host. [logical-dispatch-logs.sha256](logical-dispatch-logs.sha256) records
checksums and relative paths, including the failing reproduction and compile
log. Mako runtime and protocol source were unchanged; unrelated engine and
proof gates were not repeated.

One intermediate integration compile failure attempted to name the private
pager module from outside core. The public-page API checks remain; the test
no longer tries to import that private header type. The failed log is retained.

## Phase 1 disposition

This qualifies backend separation for the model entry point, with mapped
ordinary SQL and explicit errors for unmapped storage. It does not provide a
Mako SQL database or full SQLite compatibility. Phase 2 must supply and qualify
the shared Mako client transaction contract before any SQL results use it.
Read opacity, transaction modes, cursor invalidation, uncertain outcome recovery,
and compatibility implementations remain required work.

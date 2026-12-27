# Transactional schema-version assignments

Mako SQL accepts `PRAGMA schema_version=N` with SQLite's ordinary nondefensive
behavior. The signed 32-bit value is Mako catalog metadata, committed with rows,
indexes and schema definitions. Whole-transaction and savepoint rollback restore
it. Read-only handles and `query_only` return `SQLITE_READONLY`, including a
setter prepared before `query_only` was enabled.

The parser follows SQLite's header-argument conversion rather than ordinary SQL
expression evaluation. It handles signed decimal and unsigned hexadecimal
prefixes, fractional spellings, quoted text and out-of-range values. DDL increments
the cookie with 32-bit wraparound. The fixture importer writes the source cookie
and verifies the result before publishing a template. It no longer requires the
source's DDL history to match the reconstruction history.

## Schema cache changes

A cookie is an equality check, not a monotonic revision. Assignments can decrease
it, and DDL can wrap it to zero. Logical connections now rebuild from their own
certified Mako view instead of adopting the shared cache by numeric version
order. An assignment invalidates the local cache even when it sets the existing
value. Reprepare preserves private catalog edits and any read view already
exposed by an active cursor.

A fresh connection always reads the logical catalog before trusting a cookie.
Without that check, a database containing tables with cookie zero looked like a
fresh empty database. The first implementation passed the initial model cases
but failed the native reopen test with `no such table: z`. A separate shared-cache
model test reproduced the same bug before the initial-load fix.

Rolling back a schema-version assignment aborts an active persistent table cursor
with `SQLITE_ABORT_ROLLBACK`, even for an unchanged assigned value. The SQLite
reference probe and Mako histories cover both whole and savepoint rollback.
Ordinary committed assignments preserve active readers and their current rows.

## Qualification

Both RocksDB and Masstree pass 117 native SQL cases, seven SQLite differential
cases, five replica histories and seven multi-owner histories. Each engine also
passes one CLI formatter test, 14 CLI process tests with hooks, 13 production CLI
process tests, two corpus-runner tests and 158 selected upstream SQL cases.
Strict Clippy and production dependency checks pass. The logical model passes
79 tests; the core passes 1,874 tests with nine ignored. Source preparation and
component inventory checks pass. The frozen source hashes match after all gates.

The [507-artifact manifest](schema-version-logs.sha256) records the evidence.
The observed corpus executable hashes are
`708167f036b1b91835d56ba572768e6266769904ec43dd65554da76dbce3bba9`
for RocksDB and
`893f204353ac590d948f557d13293fae2e17810281601d0be2cc051f9d22ccb3`
for Masstree.

The new differential case compares typed rows, primary result codes and autocommit
state against pinned SQLite 3.50.4. Native cases cover WAL and rollback policies,
literal conversion, reopen, DDL wraparound, private schema changes, peer reprepare,
active readers and write refusal. The model also checks connections sharing one
Turso database and table-valued functions after schema reload.

The replica histories now check cookie zero after an acknowledged commit and
leader replacement, durable cookie 17 versus aborted private cookie 91 after
leader death, and cookie -1 after resolving an original lost commit. The
multi-owner history includes cookie zero in a commit whose coordinator dies after
only one participant installs it. Recovery must expose the same rows, index,
catalog and cookie through fresh processors on both owners.

The runner imports source cookies 91, zero, -1 and both signed 32-bit extremes.
Its cases check clone contents, DDL increments, rollback, read-only clones and
unchanged SQLite input bytes. The source reader remains bundled SQLite 3.50.2;
the separate differential oracle remains 3.50.4.

The frozen Mako implementation tree is
`c67b0308ccb4ad0eda420048debaa4a0c3cb6ed9` over
`e4e1a4f25a39683a9dba512261d4cff72d9d9db4`. The 21-patch Turso tree is
`05aa17fd0ccf0c06153378a3053d2b3995e48483` over upstream
`a574b02af3fd637a620b62525c6b62250c887654`. The manifest records source, commands,
logs, SQLite probes, failed native fixtures and retained corpus artifacts under
`/var/tmp/mako-turso-sql-build`.

Four original model tests and a native assignment test failed before the first
fix. Their logs and the later zero-cookie reopen failure remain preserved. The
first reader-rollback C diagnostic printed an invalid extended code because its
`printf` arguments reset the statement and read an unavailable column in an
unspecified order. The corrected probe records each operation separately and
asserts exact step, extended and reset codes of 516. The earlier diagnostic is
not a passing error-code comparison.

A remaining prepare-time difference is recorded by a separate SQLite probe.
SQLite can prepare the setter while `query_only` is active and refuses it only
when stepped. The current logical frontend returns READONLY during preparation.
A statement prepared before enabling `query_only` is covered by the passing
execution checks. The subsequent [query-only checkpoint](query-only.md)
resolves that prepare-time difference.

This patch changes logical Turso behavior and fixture tooling. Native Turso still
ignores schema-version assignments. The later [defensive mode
checkpoint](defensive.md) adds a connection setting for Mako SQL. Open items
at the original checkpoint included the full applicable Mako corpus,
TEMP/ATTACH, C API and reset/finalize
compatibility, unsupported fixture forms and broader sanitizer qualification.
The earlier four generated-default queries, shared-KV suite and upper gate are
not repeated for this checkpoint. Their components have no production changes.

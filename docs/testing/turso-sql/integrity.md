# Logical storage integrity checks

`PRAGMA integrity_check` and `quick_check` now ask Mako to verify logical storage
before Turso runs its SQL constraint and index checks. The provider reads the
same certified transaction as the statement, including its private writes.
No SQLite pager or database file participates in this verification.

The structural pass matches the catalog's table/index descriptors with stored
roots and their allocator metadata. It traverses each live tree, decodes every
node and record, rejects duplicate identities and references, checks strict key
order with Turso's comparator, and requires equal leaf depth. It then scans the
SQL namespace to find objects with no live reference or retired generation.
The check also validates persistent control keys and garbage-collection jobs.
Retired generations can be partly reclaimed, so their object ownership is
checked without requiring them to remain traversable trees.

Index records retain SQLite's numeric, NULL, collation and descending-key
comparison rules. Table records may have fewer fields after ADD COLUMN; Turso
supplies defaults during the semantic pass. Malformed record headers, invalid
index rowids and trailing payload bytes are corruption diagnostics.

The storage library now has a paginated prefix-read contract. Each page uses
the current retained reader or staged writer, including read-your-writes and
certified range dependencies. Pages contain at most 16 objects. Bookkeeping
has a 262,144-reference limit; exceeding it is an execution error. The check
reports the first structural defect and ends traversal. Backend failures and
resource limits never turn into a clean result or a corruption row.

Once structure is valid, Turso checks NOT NULL, CHECK and STRICT constraints,
index membership and the existing uniqueness/cardinality rules. quick_check
keeps its existing narrower semantic checks. Logical providers that do not
implement the callback still reject the operation. The physical Turso path
keeps its existing checks. The callback can yield; re-entry resumes it without
repeating result publication, and abandoning a suspended read releases it.

## Failure and regression evidence

The first full Mako corpus probe stopped after 43 passes. Its first failure was
`affinity-any-strict-index-comparisons`, which reached the old physical-only
integrity opcode. The 44-case result, SQL trace, database and executable/source
identities remain preserved. This probe does not establish full-corpus coverage.

Three logical model regressions failed on that rejection before executor
wiring. Seven storage contract tests failed against the new API's initial
unsupported implementation. The completed storage suite adds checks for
missing/unreachable objects, cross-node duplicate IDs, invalid separators,
unequal leaf depths, malformed control records, schema/root mismatches, corrupt
GC ownership and invalid paginated scan results. Valid clear/drop generations
are checked throughout partial collection without any checker writes.

The initial model-test build used a nonexistent completion method and did not
run tests. The first executor build borrowed temporary diagnostic text and
also did not run tests. Corrected builds pass. The native histories cover
private DDL and savepoints, fixed read-only and query_only connections, malformed
record payloads, and an old reader that still sees valid objects after another
transaction damages the latest version.

A focused Mako corpus run passes 87 cases, including the entire affinity file,
expression-index checks and the new transaction histories. A separate 24-case
upstream integrity file passes 22 cases and preserves two ATTACH feature-gate
failures. The passes include STRICT/generated columns, defaults added by ALTER,
CHECK/NOT NULL constraints and table-valued PRAGMAs.

The SQLite 3.50.4 differential history compares results, error codes and
autocommit state through private schema/index changes and rollback. A separate
C reference probe confirms SQLite's existing partial-index cardinality behavior;
this patch does not change those frontend rules. An earlier CLI attempt to
construct that reference fixture failed and remains in the logs.

## Qualification

Both RocksDB and Masstree pass 124 native SQL cases, nine SQLite differential
cases, five replica cases, seven distributed cases and 85 shared-KV histories.
The replica tests now run integrity checks after failover. Distributed checks
cover table/index objects split across owners and recovery from lost replies.
Each engine also passes one CLI formatter test, 14 process cases with hooks,
13 production process cases, two corpus-runner cases and 283 selected SQL cases.
Strict Clippy and production dependency checks pass.

The storage component passes 36 tests and strict Clippy. The logical model
passes 88 tests, and the core passes 1,874 with nine ignored. Source preparation,
component accounting and the final frozen-source hash check pass.

The [929-artifact manifest](integrity-logs.sha256) records the evidence.
Corpus executable hashes are `c369677891a9bd9e922a4ff2a957b4bf7585ec1376b00bd92799b05b1680b287`
for RocksDB and `7955d8b40975db8a80655eca9a135faa5aaf3c4759a67e57cd389606e421e984` for Masstree.
Artifacts and retained database hashes are under `/var/tmp/mako-turso-sql-build`.

The frozen Mako implementation tree is
`9a99dfe208b48c330750a09fdd7dc917d1e298ec` over
`7d448046914025d754cb69956bdc04af2107f28a`.
The 23-patch Turso tree is `b971943b0c981414f14b37bf526974f4d39e5388`
over upstream `a574b02af3fd637a620b62525c6b62250c887654`.

Full corpus coverage, larger record/verification limits, TEMP/ATTACH,
WITHOUT ROWID, the C API and broader sanitizer/performance qualification remain
open. Physical engine and journal recovery are separate from SQL object checks.
The next step is to continue the full Mako corpus and retain its next failure.

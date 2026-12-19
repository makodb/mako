# SQLite dynamic strings and variadic formatting

Patch 0176 implements all eleven `sqlite3_str` functions, `sqlite3_vmprintf`
and `sqlite3_vsnprintf`. The series reconstructs Turso commit
`4404f8837e15ce4df524a38fb2641bf94e8803fe`, tree
`9d1e78e56eef8cff8bfa8488ba4e4a191cf01b69`.

## Buffer and argument ownership

A new builder captures the connection's length limit at creation.
Closing the connection or changing the limit leaves the builder usable.
The buffer records a byte length so it can contain interior zeros. The
pointer from `sqlite3_str_value` supports edits until the next builder
operation. Finish destroys the builder and returns a separate allocation
for `sqlite3_free`. An untouched builder finishes with NULL. Appending
an empty string can instead yield an allocated empty result. Reset frees
the buffer and preserves any error.

The C shim decodes each argument using its promoted C type and copies
incoming `va_list` values before traversal. The formatter consumes
ownership of `%z` text. In the C interface `%n` writes the byte count
including the builder's existing prefix. SQL continues to skip that
argument. The string builder, allocated results, fixed buffers and SQL
use the same Turso conversions.

## Comparison with SQLite 3.50.4

The previous library failed to link the new consumer. Its first draft
matched all 31 observations in four modes. A separate comparison checked
1,587 outputs across 13 format strings, nine buffer sizes per format
plus allocated results, and 1,457 builder length and limit combinations.
It found 24 differences.

- When a conversion needs more temporary space than the fixed buffer
  permits, SQLite keeps the prefix already written.
- SQLite copies repeated characters in doubling chunks. A chunk can
  fail to fit while the final character and a shorter suffix still fit.
  The second draft left one difference in a nine-byte buffer. After
  the first failed growth, a subsequent oversized append must be
  skipped in full.

The final fixture adds these cases, C integer widths, pointer formatting
and a direct `sqlite3_snprintf` call with an interior zero. The SQL mode
creates a quoted table name, inserts and reads an escaped value, closes
the database and finishes a previously created builder. All four modes
now compare 37 observations. The separate comparison matched all 1,587
outputs on the corrected model build.

The installed libraries for both RocksDB and Masstree also matched
all 1,587 outputs. This comparison uses private memory connections.
The native fixture runs include registered Mako databases.

| Installed provider | Matched cases | Matched observations |
| --- | ---: | ---: |
| KV model with related controls | 39 of 40 | 1,083 in the 39 passing cases |
| RocksDB | 13 of 13 | 411 |
| Masstree | 13 of 13 | 411 |

The model's only failing case was `runtime-limits/instructions`.
The previous library produced the same output. Both accepted
`SELECT 1` with instruction limits of 1 and 40. The pinned reference
returns SQLITE_NOMEM until the limit reaches 42. The
[runtime-limit history](runtime-limits.md) records differences between
reference builds. This case remains in the suite and passes with
[patch 0177](instruction-limit.md).

The binding passed 23 tests, SQL components passed 156 and Turso core
passed 1,905 with nine ignored. Strict binding and owned Clippy checks,
C11 and C++17 function pointer checks, and 33 utility checks per library
passed. The C consumer and variadic wrappers ran under AddressSanitizer
and UndefinedBehaviorSanitizer with leak detection. The Rust library
was uninstrumented. Allocation fault injection, other platform ABIs and
exhaustive format coverage remain open.

Run the four focused cases inside the prepared build container.

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures string-builder
```

See the [artifact hashes](string-builder-logs.sha256) for the source
snapshots, earlier differences, corrected comparisons and native runs.
The [symbol inventory](c-api-symbols.md) records the ABI surface.

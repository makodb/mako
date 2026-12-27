# Zero-BLOB parameter bindings

Patch 0121 integrates `sqlite3_bind_zeroblob` and `sqlite3_bind_zeroblob64`,
with lazy zero-filled values through SQL execution and fallible conversion when
contents are needed. The maintained 121-patch series reconstructs
`ac1c36c6a6529ae7359318d9adb8fc71c522192e`. Both Mako engines pass the scoped
native and corpus checks below. Full SQLite compatibility remains incomplete.

## Binding behavior

SQLite release and debug libraries agree on 961 observations covering both APIs,
negative 32-bit lengths, extreme lengths, parameter range, statement state,
destructor lifetime, length limits and later limit increases. The 32-bit API
can bind a value larger than the current limit and defer rejection until the
VM reads it. The 64-bit API checks the limit before statement state, parameter
range or replacing an old binding. Its size rejection returns `SQLITE_TOOBIG`
without replacing the connection's saved error.

The first prototype differs on 228 saved-error observations. The correction
matches all 961 observations. Fourteen additional observations cover compact
expanded SQL, unused parameters and schema recompilation. Sixteen more cover
table writes, incremental BLOB edits, rollback, destructor reentry and clearing
bindings from a scalar callback. All 991 observations match both SQLite
references. Three groups preserve the storage fixture's complete observation
set for later native execution.

The corrected eager prototype passes 1,884 core tests with nine existing
ignores, 18 binding tests, all 733 selected integration cases including 226
logical models, and 24,489 SQL cases with 873 existing skips. Checkpoint and
statement-frame allocation tests and PostgreSQL compilation pass. Strict binding
lint passes; core lint retains its 104 baseline findings. Four typed C/C++ header
consumers and six ASan/UBSan/leak-enabled C fixture runs pass. The database
libraries in those sanitizer runs are uninstrumented. These are standalone
results, not native Mako qualification or complete SQLite compatibility.

## Memory failure and lazy correction

Under a 384 MiB address-space limit, both SQLite references pass seven
observations that bind one billion zero bytes and inspect the value's length,
type or result byte count without requesting its contents. The prototype aborts
on a one-billion-byte allocation before its first query observation. Its
original binary, source hashes, stderr and signal status are preserved in
`sql-bind-zeroblob-memory-before-01.json`.

Deferring allocation until the VM reads a parameter is insufficient. The stable
implementation of Turso's `try_vec` helper also wraps an infallible allocation.
Returning an early memory error or raising the test limit would not reproduce
SQLite's successful constant-space reads.

A separate draft adds `Value::ZeroBlob` and `ValueRef::ZeroBlob`, constant-space
cloning and comparison, and fallible materialization when an operation needs
bytes. Bindings use the original shared value container and retain the original
`ProgramState::get_parameter` signature. Expanded SQL renders `zeroblob(n)`
without allocating the payload. Length, type, numeric conversion and substring
operations handle the lazy representation directly. Record and spill writers
retain ordinary BLOB bytes. Serde emits the existing `Blob` variant and sequence;
its focused JSON serialization test verifies equivalence and rejects a new
`ZeroBlob` wire variant.

The first lazy build passes the original seven memory observations, all 991
bounded C observations and two value tests. Another eight large-value
observations expose differences in copying, binding, callback results and
explicit content reads. All seven probe modes differ, including four process
aborts. Those failures remain in `sql-zero-blob-value-memory-before-01.json`.

The corrected C implementation preserves lazy values through `bind_value`,
`result_value` and `result_zeroblob`. Like SQLite, `value_dup` materializes its
independent copy and can fail without changing the connection error. Explicit
content access uses fallible allocation; failure produces a null value and
preserves the statement or callback memory error. The external extension ABI
still receives ordinary contiguous BLOBs through a fallible conversion.

`sql-zero-blob-values-fourth-01.json` passes all **1,006 C observations**
(991 bounded, seven original memory checks and eight added memory checks), three
Serde/value tests, 18 binding tests and strict binding lint. The address-space
ceiling remains 384 MiB. Source hashes are unchanged throughout that run.
Earlier compiler and lint failures are retained, including the explicit
raw-pointer borrow correction.

A further 448 observations cover 56 scalar, aggregate and JSON expressions with
four sizes and both lazy and materialized bindings. The first lazy library has
nine representation differences in JSON error positions and BLOB rejection
messages. The correction removes all nine. The remaining eight reference
differences concern `soundex`, which is absent from both C candidates; the
captured eager library reproduces the same eight differences. Thus 440 of 448
observations match SQLite, all 224 representation pairs agree, and this is not
a complete compatibility pass.

## Consumer checks and remaining work

The lazy draft passes 1,886 core tests with nine existing ignores. The first
broader build stops at an FTS match and eight PostgreSQL matches. Those are
corrected. Four typed BLOB and Serde tests, PostgreSQL compilation and the bytea
format test pass. Core lint has exactly the same 104 diagnostics as the
preserved baseline. Strict core lint still fails.

Further builds expose missing BLOB matches in dbhash, the SDK, Rust bindings
and SQL generation. The SDK regression then fails because its byte-count
getter returns `-1` for a lazy BLOB. The correction preserves constant-space
counts and materializes requested bytes into buffers retained for the current
row. All 42 SDK tests, including cross-column pointer lifetime, row advances and
reset, pass. All 27 dbhash encoding tests and both Rust binding conversion tests
pass. The public Rust `Value` enum remains unchanged. The SQL runner builds
after the consumer fixes. The generator boundary test passes with the corrected
package name; the original command failure is retained. Integration compilation
then identifies six callers of the newly fallible text getter. Those are
adapted in edit 22 and pass the later integration build. The latest core lint comparison still
matches all 104 baseline diagnostics exactly.

A separate probe runs 26 text-producing scalar and aggregate expressions in
fresh processes under the same 384 MiB limit. Both SQLite references agree. The
captured lazy library aborts in 22 cases, returns `SQLITE_TOOBIG` instead of
`SQLITE_NOMEM` for `quote` and `hex`, and matches two cases. These results are
retained in `sql-zero-blob-text-memory-before-01.json`.

The correction makes text coercion fallible and propagates errors through
scalar functions, `printf`, concatenation, aggregates, statistics and FTS.
`quote` and `hex` now request input bytes before checking output length, matching
SQLite's allocation-error ordering. A partial formatting edit first breaks the
rewritten trim method; the compiler also identifies test callers and an
unfinished hex return. Those failures and their corrections are retained.

`sql-zero-blob-text-after-01.json` passes all **1,032 C observations**, including
the 26 new memory cases, with the ceiling unchanged. It also passes 1,891 core
tests with Serde enabled and nine existing ignores, 18 binding tests, strict
binding lint and PostgreSQL compilation. Source hashes remain unchanged. The
448-case scalar comparison still has all 224 representation pairs equal and
exactly the eight known `soundex` differences.

Further probes identify two conversion gaps. Eleven date/time memory cases agree across
both SQLite references. The candidate returns a null SQL row instead of a memory
error in ten, and aborts while reading the `strftime` format in one. Separately,
96 vector observations agree across both binding representations in the eager
library. Every one of the lazy library's 48 pairs differs, including valid
zero-filled dense vectors. These are Turso extension comparisons, not SQLite
reference results. Vector parsing now uses fallible owned bytes in an isolated
edit, including sparse index consumers. The captured corrected library passes
all 96 observations and all 48 representation pairs.

Date/time evaluation-order probes add twelve cases with null or invalid earlier
arguments. SQLite skips later conversions in those cases, but reads the
`strftime` format before its date arguments. The candidate initially differs
in four cases, including two aborts. A further 96 bounded observations expose
three lazy-format differences: a zero-filled format must produce empty text.

The correction requests bytes fallibly at each argument's actual evaluation
point and preserves the null and invalid-input returns. Date/time helpers now
propagate allocation errors. `sql-zero-blob-datetime-after-01.json` passes all
**1,151 C observations**, including the 119 new date/time checks, under the
unchanged limits. It also passes 1,891 core tests with nine existing ignores,
18 binding tests, strict binding lint and PostgreSQL compilation. Source hashes
remain unchanged throughout the run.

The next `instr` probe exposes eleven differences in 72 bounded observations.
A lazy BLOB needle makes the candidate count characters instead of bytes when
the haystack contains multibyte UTF-8. Eight memory-order cases expose three
more differences: SQLite returns `1` for an empty needle without materializing
the billion-byte haystack. Edit 23 corrects those branches and adds SQL
regressions. Three added unit tests then reproduce incorrect UUID encoding,
UUID decoding and array containment for lazy values. Edit 24 preserves the
existing BLOB behavior in those consumers without allocating the payload.

`sql-zero-blob-instr-after-01.json` passes all **1,231 C observations** and
1,894 core tests with nine existing ignores. The new UUID and array regressions
pass. Binding tests, strict binding lint and PostgreSQL compilation also pass.
All source hashes are unchanged. The 448-observation scalar comparison still
has no representation differences and exactly the eight baseline `soundex`
differences.

Four typed C/C++ header consumers pass. Ten ASan/UBSan/leak-enabled fixture
runs compare 1,159 bounded observations per implementation. All pass, with the
database libraries uninstrumented. A separate binary serialization probe checks
the original four-variant value encoding. Its first build refuses the copied
lockfile. An offline refresh changes no dependency versions. The second build
finds an import of a private module in the probe; it now uses the public
`Numeric` reexport. Both failures remain available. The corrected probe passes
all 36 bincode, CBOR and JSON comparisons and roundtrips against an independently
derived four-variant value type. Lazy values decode as ordinary BLOBs.

The C array diagnostic has 180 matching observations, but 156 reject preparation
because custom types are disabled. Only 24 execute queries. This does not
qualify the enabled array implementation. The direct array containment unit
regression above separately tests its corrected consumer.

The edit 24 lazy draft passes all 733 selected integration cases, including 226
logical models, and the seven allocation tests. Its full SQL selection passes
24,494 cases with 874 skips. Five added SQL regressions execute; the UUID SQL
case retains its strict-capability requirement and skips. The direct UUID unit
tests pass separately. Core lint retains exactly its 104 baseline findings.

A later rowid-seek probe exposes six differences in 96 table/index observations.
Both SQLite references agree. The lazy representation takes the numeric branch
for `id > ?` and `id >= ?`, although integer rowids sort before all BLOBs. Two
SQL regressions reproduce the failure. Edit 25 adds the lazy value to the
existing BLOB branch. Its focused run passes all **1,327 C observations**, 1,894
core tests, 18 binding tests, strict binding lint and PostgreSQL compilation.
The broad run for this exact revision also passes all 733 selected integration
cases, seven allocation tests and **24,496 SQL cases**, with 874 skips. Both new
seek regressions execute and pass. Core lint has exactly the same 104 baseline
findings, with none added or removed. All source hashes remain unchanged.

The native-page diagnostic has eight matching observations, but every query
fails preparation because `sqlite_dbpage` is unavailable. It does not qualify
the optional native-page writer. Mako does not use that page interface.

The first Mako workspace compile identifies a missing `ZeroBlob` match in a
test projection. The isolated provider now adapts CLI and corpus output plus
five test helpers. CLI BLOB encoding allocates fallibly and moves its encoded
string into the JSON object. It also moves the row's values into the output
record, avoiding the JSON macro's extra payload copies. Existing error cleanup
still handles conversion failures. Small JSON metadata allocations remain part
of the broader allocation audit. A formatting command failed before changing
provider source; its artifacts and source verification are preserved. The
corrected provider passes the entire Mako SQL workspace's all-target compile.

Four native C fixture modes reuse the frontend sources and cover 32 observations.
Three added native SQL tests cover bound rowid/index comparisons, savepoint
rollback and table/index restart under both journal policies. Both engines pass
all 36 selected fresh-process cases, including 13,988 C observations per engine.
Strict owned lint passes on both engines, and the two CLI/corpus output tests
pass. Source and protected archive hashes remain unchanged. The large standalone
binding and seek grids exceed the native fixture's catalog limit and are not
claimed as native coverage.

The native corpus run passes both new rowid-seek cases on each engine. Its first
date/time and `instr` runs stop before SQL because the runner lacks the default
fixture path. All eight setup errors and histories remain retained. The corrected
invocation supplies the existing, hash-verified default fixtures and uses the
same captured binary. All four affected cases pass on each engine under the
original 180-second file and 90-second query deadlines. The combined audit
verifies twelve passing case occurrences, six per engine, without replaying
uncertain SQL.

The added seek fixture also passes 96 observations per implementation with
ASan, UBSan and leak checking. The database libraries remain uninstrumented.
A temporary index captures the full 71-file frontend change. Two patch-format
attempts fail before integration: an incorrect expected diff exit code, then
blank trailing context removed in a way that changes Git's end-of-file handling.
Both failures are retained. The corrected patch trims blank context at hunk
edges, adjusts hunk ranges and represents internal blank context as explicit
empty-line replacements. A fresh replay of all 121 patches reconstructs the
exact qualified tree and source hashes. Integration verifies that tree and all
843 provider files against the captured qualification sources.

The byte-access inventory contains 583 sites, including tests. Borrowed-byte
getters and wildcard matches still need review. Some content-producing Rust
helpers now return `Result`; their callers must propagate allocation failures.
The broader allocation audit and remaining compatibility gates are open.

The [evidence manifest](zero-blobs-logs.sha256) records terminal probe, edit and
qualification records. Paths are relative to
`/var/tmp/mako-turso-sql-build`. The eager draft is
`/build/turso-bind-zeroblob-draft`; the qualified lazy-value source is
`/build/turso-zero-blob-values-draft`. The integration record is
`sql-zero-blob-integration-land-01.json`. Earlier failures remain evidence of
those revisions and do not become passes when a later revision passes.


## Mainline catch-up

The feature checkpoint is `6c74c144d`. It merges mainline through
`7261fef461e73c37a9d6f2eda66a679d084a9cd5`, which changes a clock unit test and
adds book diagrams. The book conflict preserves the SQL component and both APIs'
shared-KV dependency. All five distributed-clock tests pass, including the
exhaustion regression. This run uses native Rust tests; it does not claim a new
Miri run. The component census and SVG XML checks pass. No SQL or storage
implementation changes come from this catch-up.

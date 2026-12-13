# 64-bit text bindings and callback results

Patch 0122 adds `sqlite3_bind_text64` and `sqlite3_result_text64`. The maintained
122-patch series reconstructs `76ddf8aed5b1e79ec22fc547c474822bd495c360`.
The integrated source matches the candidate qualified below, including the
BOM allocation correction. Full SQLite compatibility remains incomplete.

SQLite 3.50.4 release and debug builds agree on 10,712 observations covering
UTF-8, native UTF-16 and both explicit UTF-16 byte orders, lengths, statement
state, parameter range, NULL input, buffer ownership and saved errors. Another
632 observations cover byte-order marks, embedded NULs, odd byte lengths and
surrogate conversion. Both APIs are absent from the captured integrated
frontend, as recorded by the original probes.

The candidate preserves UTF-8 bytes and converts UTF-16 to the frontend's UTF-8
representation. A leading UTF-16 byte-order mark overrides the requested order
and is removed. Input lengths count bytes; odd UTF-16 lengths omit their final
byte. Input length checks precede conversion. Binding can succeed when conversion
makes the value exceed the length limit, leaving rejection to execution. The
result setter checks the converted length immediately. Requested allocations
are fallible. Typed public declarations include the four encoding constants.

The first build rejects two implicit raw-pointer borrows. The corrected version
passes all 11,344 observations, 18 binding tests and strict binding lint. A later
memory probe retains six differences across thirty observations. Under a 384 MiB
address-space limit, converting a readable 160 MiB UTF-16 input fails in both
SQLite references. SQLite retains the failed binding and its input ownership;
after restoring memory availability, a read can use that binding. The candidate
instead returned NULL and released the custom input too early. Callback result
cleanup also released the custom buffer before SQLite did.

The correction stores the unconverted input in the parameter's existing owner
slot. `SQLITE_TRANSIENT` keeps a private copy. Execution and expanded SQL retry
conversion; clearing, replacement and finalization retain the original ownership
rules. Failed callback result conversion keeps the input until replacement or
callback cleanup. An edit-script assertion failed before any source write; its
record verifies unchanged source. The corrected edit passes all thirty memory
observations under the original limit, all 11,344 bounded observations, 18 binding
tests and strict binding lint. Fifteen further failed-binding histories pass all
93 observations for clearing, replacement, expanded SQL, repeated allocation
failure and invalid parameter indexes. A follow-up edit adds a pending flag so
ordinary steps do not scan every parameter owner. That exact revision passes all
11,467 C observations, 18 binding tests and strict binding lint. These are focused
standalone results.

Four strict typed C/C++ header consumers and 32 ASan/UBSan/leak-enabled fixture
runs pass. Each implementation matches 11,344 bounded observations. The database
libraries are uninstrumented; the address-space-failure probes remain separate.

The existing C regression selection completes 182 cases and 43,452 observations.
Of those, 180 cases match SQLite. Two paused-writer rollback cases return BUSY and
retain transaction state where SQLite completes rollback. The captured 121-patch
library reproduces both differences exactly. These remain compatibility failures;
the selection is not a complete pass. All source hashes remain unchanged.

Successful UTF-16 cleanup exposed another difference: inside the custom input
destructor, SQLite's expanded SQL still reads the original bytes. The candidate
had already exposed the converted text. The original eight histories retain
three differences; forty expanded histories retain twelve. The fix gives SQL
inspection a temporary view of the original bytes during cleanup, bounded by
the input length. Nested callbacks preserve their outer views. Execution keeps
the converted value, and cleanup needs no second input allocation.

That revision passes all 11,803 focused C observations, six shared-inspection
core tests, 18 binding tests and strict binding lint. Three further nested
cleanup histories match all 18 observations; their original nine differences
remain recorded. Eight storage histories match 224 observations for ordinary
TEXT rows, bound index lookups, savepoints, rollback, table rename and handle
close/reopen. Four typed C/C++ header consumers and 150 sanitizer-enabled runs
pass 11,922 observations per implementation. The database libraries remain
uninstrumented. The repeated 182-case regression selection retains exactly the
same two baseline rollback failures and no additional differences.

The native provider includes these 59 bounded C modes and two tests that
restart both Mako participants after text64 writes, schema changes and rollback.
Both engines pass 92 selected cases and 730 C observations each, including both
WAL and rollback journal restart policies. Strict owned lint passes on both.
The terminal audit verifies source, native archive, binary and log hashes and
compares all 178 selected C output files with the captured SQLite observations.
The frontend revision includes Rust reexports for both C functions and the
maintained nested and storage fixtures. This qualification covers edit 07.

A separate callback-error control matches all 56 observations from both SQLite
builds. A destructor prepares failing sibling SQL; successful binding and result
cleanup preserve its error state. No error-state correction was needed. The
fixture is now maintained in the corrected frontend and native catalog.

A later memory check covers the allocation needed to remove a byte-order mark.
With a 160 MiB input under the same 384 MiB ceiling, both SQLite builds copy
and release the custom input before conversion fails. The candidate releases it
later, producing four differences. With a 240 MiB input, copying itself fails:
SQLite releases custom input and leaves a NULL binding. The candidate retains
the original input, producing five differences. Both probe records retain all sixty observations
and every original difference. The correction below now matches these observations.

A separate draft, `/build/turso-text64-bom-draft`, now distinguishes copying from
conversion. It releases original ownership at the copy attempt, keeps a successful
copy when conversion fails, and leaves NULL after a failed copy. Its source record
is `sql-text64-bom-edit-01.json`. It passes all 12,105 focused C observations,
including every BOM-copy and conversion failure under the unchanged 384 MiB
ceiling, six shared-inspection core tests, 18 binding tests and strict binding
lint. Four typed header consumers and 166 sanitizer-enabled runs pass 11,978
observations per implementation. The database libraries remain uninstrumented.

`sql-text64-bom-edit-02.json` adds only the callback-error fixture already covered
by those sanitizer runs. A new independent provider,
`/build/mako-sql-text64-bom-draft`, adds its eight modes while preserving the prior
provider and both restart cases. The corrected native run selects 100 cases and
786 C observations per engine and passes, including both full participant
restart policies and strict owned lint. Its terminal audit checks all 200 cases,
194 C output files, source maps, native archives, binaries and logs. The repeated
182-case C regression selection preserves exactly the same two baseline rollback
failures across 43,452 observations; its compatibility gate remains false.
The earlier native run on edit 07 remains separate evidence.

The behavioral oracle remains pinned to SQLite 3.50.4. Current online
[binding documentation](https://www.sqlite.org/c3ref/bind_blob.html) and
[result documentation](https://www.sqlite.org/c3ref/result_blob.html) describe
`SQLITE_UTF8_ZT`, which is absent from this pinned oracle. Its addition is not
inferred from these results. Malformed Unicode observations characterize the
pinned build; they do not establish a stronger public validity guarantee.

The [evidence manifest](text64-logs.sha256) records immutable terminal records
relative to `/var/tmp/mako-turso-sql-build`. Both candidates start from the
121-patch tree `ac1c36c6a6529ae7359318d9adb8fc71c522192e`. The original candidate,
`/build/turso-text64-draft`, is frozen at `sql-text64-edit-07.json`; its provider
is recorded in `sql-text64-provider-edit-01.json`. The corrected candidate is
`/build/turso-text64-bom-draft`, frozen at `sql-text64-bom-edit-02.json`, with its
independent provider in `sql-text64-bom-provider-preparation-01.json`.

The integration preflight replays all 122 patches from the pinned upstream
revision and compares every qualified frontend source hash. Four owned provider
files add the C fixture catalog and both restart tests. The integration record
verifies the managed checkout and provider files after applying the patch.
A final whitespace check found sixteen lone context spaces in the patch file.
Normalizing those lines preserves the exact frontend tree; the original check
and patch remain retained. No implementation changed.
The C inventory now declares and exports 130 functions on both engines, with
148 reference functions and three globals still missing. Full SQLite
compatibility and the earlier corpus, allocation and recovery gaps remain open.

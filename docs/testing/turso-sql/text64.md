# 64-bit text bindings and callback results

The integrated frontend still lacks `sqlite3_bind_text64` and
`sqlite3_result_text64`. A separate candidate implements both APIs over the
qualified 121-patch tree. It is not integrated. Callback reentry checks and
qualification on both Mako engines remain.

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

The behavioral oracle remains pinned to SQLite 3.50.4. Current online
[binding documentation](https://www.sqlite.org/c3ref/bind_blob.html) and
[result documentation](https://www.sqlite.org/c3ref/result_blob.html) describe
`SQLITE_UTF8_ZT`, which is absent from this pinned oracle. Its addition is not
inferred from these results. Malformed Unicode observations characterize the
pinned build; they do not establish a stronger public validity guarantee.

The [evidence manifest](text64-logs.sha256) records immutable terminal records
relative to `/var/tmp/mako-turso-sql-build`. The isolated checkout is
`/build/turso-text64-draft`, based on tree
`ac1c36c6a6529ae7359318d9adb8fc71c522192e`. Its latest source record is
`sql-text64-edit-05.json`; the passing focused run is `sql-text64-after-04.json`.
A separate native provider now contains 843 hash-verified files from the current
Mako worktree and links this frontend. Its storage fixtures and execution gates
are still to be added. The integrated C inventory remains at 128 exported functions. Full SQLite
compatibility and the earlier corpus, allocation and recovery gaps remain open.

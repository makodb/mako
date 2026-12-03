# Incremental BLOB operations and byte-preserving TEXT

The candidate adds logical BLOB reads, writes and reopen to Turso over Mako.
It retains the original transaction while a handle moves between rows. Mako
owns table records, row expiry, connection authority and commit decisions.
Persistent SQL still uses shared KV transactions and is independent of the
RocksDB facade.

This checkpoint is not yet integrated. The feature branch still has 85 frontend
patches. Four candidate patches reconstruct tree
`34e900f08fe52536ad58029c6c9ac5409ab10c06` exactly from the pinned upstream revision.
They cover C handle ownership, logical BLOB operations, raw TEXT, and reopen.
The full native C comparison is running; integration follows its results and
the downstream compilation fixes described below. Full SQLite compatibility
and the remaining recovery checks are open.

## Behavior

A BLOB handle retains its connection and statement ownership. Writes to its row
expire it, including an identical SQL UPDATE. Changes to other rows preserve it.
Rollback invalidates a writer without allowing its later close to commit a
successor transaction. Reader handles retain their certified view.

Reopen repositions the same paused statement through a logical cursor operation.
A missing row or a non-byte value expires the handle and finishes its statement
normally, preserving preceding writes. A successful reopen replaces the row
expiry pin and byte length. It retains the connection's prior diagnostic, as
SQLite does. An already expired handle returns ABORT without replacing that
diagnostic. The public header now declares `sqlite3_blob` and all six BLOB APIs.

BLOB writes can produce TEXT that is not UTF-8. The frontend stores TEXT as bytes
and checks encoding when an API requires a Rust string. SQL records, comparisons,
formatting, JSON and C value access preserve those bytes. Valid UTF-8 CLI output
remains a JSON string, including embedded NUL characters. Invalid TEXT uses
`{"text_hex":"61ff0062"}`; BLOB output retains its separate `blob` tag.
The corpus runner reports invalid string projection as an error rather than
changing the bytes. Hex projections can test such SQL values through the runner.

Optional binary Serde uses byte buffers. Current JSON, bincode and CBOR
round-trips pass, as does legacy bincode input. Legacy CBOR text tags require
the documented conversion. That retained compatibility failure is not a pass.

## Completed qualification

The combined frontend passes 1,884 core tests with nine existing ignores, 184
logical models, 48 BLOB integration tests with forced I/O yields, one raw-TEXT
integration test, 18 C binding tests and six provider tests. Strict binding
Clippy passes in both profiles. PostgreSQL compilation passes. Default core
Clippy has the same 104 errors and one warning as the prior baseline, with no
new or removed diagnostics. It is not a strict Clippy pass.

All 27 standalone C reopen traces match pinned SQLite. They cover retargeting,
length changes, missing rows and value types, bounds precedence, prior errors,
rollback, sibling handles, retained reader views and `close_v2`. The three new
Rust BLOB tests include large overflow values, wide record headers and I/O
resumption. Both engines pass 22 scoped SQL histories in total, including
reopen visibility, replacement of the expiry pin, rollback ownership and
uncertain commit identity. Both engines also pass the two direct cursor
authority checks after participant restart. The CLI's raw-TEXT restart check
passes on both engines.

The earlier raw-TEXT candidate passes all 161 native C fixture checks on
RocksDB, with 1,107 observations. Its Masstree attempt failed during compilation
because standalone and native builds shared an un-hashed C-library output in
one Cargo target directory. The collision record identifies the overwritten
artifact. The current combined run uses a separate native C build cache.

The first full raw-TEXT corpus run passed 24,203 cases, failed five and retained
873 existing skips. The failures expected replacement characters from
`group_concat`, or rejected surrogate and above-Unicode-range `unistr` output.
Pinned SQLite returns the original byte sequences. Updated hex assertions pass
all 823 cases in the two affected files. The combined candidate then passes the full frontend corpus: 24,208 cases,
zero failures and the same 873 existing skips. This run tests Turso storage;
the full applicable corpus over Mako remains required.

Downstream compilation caught a missing optional argument in the new differential
test and an unchecked-string assertion in a corpus unit test. Their corrections
are prepared separately while qualification keeps its source fixed. Both
consumer Clippy runs retain these failures. Native adapter Clippy still needs
the corrected differential target. No SQL semantic failure has been attributed
to these compilation errors.

## Reproduction records

Records and archives live under `/build` in the development container, mounted
at `/var/tmp/mako-turso-sql-build` on the host. Each qualification records source,
commands, logs and artifact hashes. Original failures remain available.

| Record under `/build/logs` | Scope |
|---|---|
| `sql-capi-blob-ownership-packaged-01.json` | Candidate patch 86 |
| `sql-blob-checkpoint-01.json` | Candidate patch 87 |
| `sql-raw-text-packaged-01.json` | Patch 88, raw-TEXT tree `7353b62af1d77530d9b20d392e2284cf4f4d6f2a` |
| `sql-blob-reopen-packaged-01.json` | Patch 89, combined candidate tree |
| `sql-blob-reopen-patch-replay-01.json` | Exact replay of all 89 patches |
| `sql-blob-reopen-after-result-02.json`, `sql-blob-reopen-readers-01.json` | 23 plus four standalone C traces |
| `sql-blob-reopen-header-01.json` | Public C BLOB declarations |
| `sql-blob-reopen-frontend-result-01.json` | Core, model, integration, binding and PostgreSQL checks |
| `sql-blob-reopen-core-clippy-audit-01.json` | Unchanged default-core diagnostic baseline |
| `sql-blob-reopen-native-result-01.json` | Scoped SQL histories on both engines |
| `sql-raw-text-native-capi-result-02.json` | Raw candidate native C results and failures |
| `sql-raw-text-native-build-collision-01.json` | Cargo C-library output collision |
| `sql-raw-text-corpus-result-01.json` | Original full corpus failure |
| `sql-raw-text-corpus-failures-reference-01.json` | SQLite byte expectations |
| `sql-raw-text-corpus-failures-after-01.json` | 823 affected SQL cases |
| `sql-mako-raw-text-consumers-result-01.json` | CLI restart passes and retained test compilation failures |
| `sql-consumer-compile-fix-01.json` | Prepared test corrections |
| `sql-blob-reopen-corpus-result-02.json` | Full frontend corpus, 24,208 passes and 873 existing skips |
| `sql-blob-reopen-cursor-authority-result-02.json` | Four direct cursor checks after participant restart |
| `sql-blob-reopen-mainline-02.json` | Latest fetch, already integrated mainline `ad12db5ee44e65f4ed26704054bb92e2a2c49ccb` |

The ongoing runs are `sql-blob-reopen-native-capi` and
`sql-blob-reopen-retained-native`. Their terminal records must be checked before
updating these claims or integrating the candidate.

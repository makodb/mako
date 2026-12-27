# Large logical records

The production storage package formerly rejected ordering keys or record values
larger than 1 MiB. Three savepoint corpus cases used 1.72 or 2 million bytes and
failed with `SQLITE_TOOBIG`; the pinned SQLite oracle passed all three. The
in-memory KV provider reproduced them through the real SQL adapter without a
Mako process. Their original failures remain in the model development records.

Large external keys and values now use 64 KiB chunks. This change is in the
feature worktree; focused native qualification passes on both engines. The format
can represent the pinned frontend's one-billion-byte limit. It does not remove
Mako's 32 MiB transaction limit or SQL staging/undo budgets. Larger transactions,
full allocation-failure handling and final compatibility qualification remain
required work.

## Representation

The database header remains version 4. Tree metadata version 2 retains the old
raw record representation. The first chunked write promotes that tree to
version 3 inside the same transaction. Both versions retain the generation and
live-byte count. New readers accept both; older readers reject version 3 when
loading the tree. Promotion and every object mutation share the operation's
private undo mark and any outer SQL savepoint.

The generation prefix already identifies the database and tree. Objects use
these suffixes after that prefix:

| Suffix | Value |
| --- | --- |
| Kind 0, 32-byte object ID | Existing tree node |
| Kind 1 or 2, record ID | Raw ordering key or record value |
| Kind 3 or 4, record ID | Chunk descriptor: version 1 and big-endian u64 total length |
| Kind 3 or 4, record ID, big-endian u32 ordinal | Up to 64 KiB of payload |

Ordering keys up to 64 bytes still live in the tree node. New external payloads
up to 64 KiB use raw objects; old raw objects up to 1 MiB remain readable. A
chunked payload has no raw object. Descriptors require a length greater than
64 KiB and no greater than the frontend limit. Each chunk must have its exact
expected length, including the final chunk. Physical keys are at most 100 bytes.

Updates preserve record identity, remove surplus chunks after shrinking, and
remove the other representation when switching between raw and chunked data.
Byte-identical updates retain reads without staging writes. Allocation accounts
for descriptors and chunks. Clear/drop retire the whole generation; bounded
collection reclaims its chunk objects alongside nodes. Integrity checks verify
references, chunk lengths, ownership, extra objects and the live-byte ledger.
Payload reconstruction reserves its result buffer fallibly and maps allocation
failure to `SQLITE_NOMEM`; this is not a claim that all SQL allocations are
fallible.

## Evidence

| Check | Result |
| --- | --- |
| New large-record regression against the old storage | Failed at the old 1 MiB limit |
| Storage component suite | 62 cases and one length-limit unit test passed |
| New storage coverage | Seven cases cover boundaries, independent decoding, every mutation failure, outer rollback, allocation limits, collection, malformed objects and legacy tree promotion |
| Production adapter with mock KV | Eight cases passed, including large indexed BLOBs and rollback after transaction-budget exhaustion |
| Public C API with mock KV | Four existing cases passed after integration |
| SQL corpus through production adapter | All 352 cases passed in 5.39 seconds, excluding compilation |
| Owned storage and adapter Clippy | Passed with warnings denied |
| RocksDB focused native cases, including both participant restarts | All 14 passed |
| SQLite differential length-limit case | Passed on RocksDB and Masstree |
| Masstree focused native cases and restarts | All 14 passed |

The native tests share the three new SQL histories with the mock target.
The nine existing native length-rejection tests now set a 1 MiB connection
limit explicitly instead of depending on a storage format limit. The
differential helper likewise applies the same requested length limit to both
SQLite and Mako. Two additional native cases restart both participants after
committing large indexed records, under WAL and rollback policies.

Development used a small isolated storage/adapter workspace and the existing
build cache. Inspection confirmed that the concurrent reader C campaign uses
independent copies of these files; its shared inputs only cover other source
directories. The tested change was then copied into the feature worktree.
That campaign's original inputs and failures remain unchanged.

Records under `/build/logs` include `sql-record-chunks-before-01.json`,
`sql-record-chunks-storage-final-01.json`, `sql-record-chunks-model-01.json`,
`sql-record-chunks-adapter-expanded-02.json`,
`sql-record-chunks-integrated-01.json`, and the completed
`sql-record-chunks-native-03.json`. The first expanded adapter test build
failed because its assertion treated fallible text decoding as a string; the
corrected build and the original compiler diagnostics are both retained.

The first native run passed all RocksDB cases, then stopped at its free-space
check before compiling Masstree. A second invocation stopped at the same check
before any compilation. The third invocation passes all 14 Masstree cases and reuses the
passing RocksDB evidence. Production code and SQL assertions are unchanged;
the only intervening test edit removes an unnecessary borrow from restart SQL
construction. Native test Clippy then passes with warnings denied. Original
compiler, lint and space-check failures remain recorded. Old cache files retain
verified contents through symlinks to the larger workspace volume.

[record-chunks-logs.sha256](record-chunks-logs.sha256) identifies terminal
records. The completed `sql-record-chunks-native-03.json` includes source verification
and all 28 passing native cases, including the 14 reused RocksDB results.
The integrated corpus result is in `sql-record-chunks-canonical-model-01.json`.

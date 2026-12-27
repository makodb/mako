# WAL threshold and planner statistics

Patches 0164 and 0165 address eight errors or mismatches in the
[50-case KV model selection](cursor-seek-path.md). The applied series
verified at tree `9a2c1d3604b366097a56fa7bfe3dcb03d825637e`.

## Automatic checkpoint threshold

The pinned SQLite CLI kept a threshold of 1000 on a new in-memory
connection. A change through TEMP persisted after rollback and applied
to main. Updating through an attachment changed the same setting.
A checkpoint reported `0|-1|-1`. Turso now uses its connection setting
and SQLite integer conversion, including leading digits, quoted text,
zero, negative values and overflow. Mako generates no SQLite WAL frames
to activate that threshold. Mako still controls recovery and durability.

An initial test compile failed on a temporary string lifetime. After
typing the closure arguments the regression reproduced the old logical
storage rejection. The updated code passed all 291 logical-model tests.
The two-engine reserved writer test verifies that the setting neither
releases the writer nor changes a second connection. The concurrent
Masstree launch failed to bind an SRPC listener before executing SQL.
The separate retry passed with the same source. RocksDB passed first try.

## Statistics after VACUUM

Logical in-place VACUUM of main now uses the nonblocking post-ANALYZE
refresh after successful execution. The builder identifies this operation
from the instruction and its catalog. EXPLAIN, VACUUM INTO, private and
attached rebuilds do not refresh main this way. A new test compares the
index chosen with SQLite after replacing and then deleting statistics.
It failed before the change. All 292 logical-model tests passed afterward.

## Qualification

- The original 50 model cases passed in 227.72 seconds, including the
  three 2,000-row planner cases.
- Each native engine passed 47 focused cases, including the six threshold
  cases and a foreign-key regression requiring a provider checkpoint.
  Each also passed all three planner cases at 256 rows. Strict native
  adapter test lint passed.
- All three 2,000-row cases exceeded the unchanged 90-second query
  deadline on each native engine. This remains an open performance gate.
  The original corpus counts are unchanged.

The diagnostic split schema setup, insertion, ANALYZE, VACUUM and plan
inspection into separate calls. A 128-row trial chose a table scan and
was unsuitable for the index assertion. Both engines picked the expected
index at 256 and 512 rows. At 512 rows the approximate VACUUM time was
20.46 seconds on Masstree and 10.36 seconds on RocksDB. These diagnostic
runs have separate statement deadlines. They do not qualify the original
multi-statement cases.

The [hashes](threshold-and-stats-logs.sha256) identify the oracle commands,
drafts, builds, original and reduced inputs, journals and native tests.
The original model executable is preserved as `before-model` in the
`sql-mockrange-stage-01` artifact directory.

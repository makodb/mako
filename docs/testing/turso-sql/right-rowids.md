# Repeated scans of preserved row IDs

In the last join of `where-random-checks-right-join-unmatched-rows`,
each left row visits all 11 products. There is no equality key for
[the preceding optimization](outer-join-cost.md). The predicate uses
`random()`, so the VM must visit the pairs in order. Both default
fixtures exceeded the [native deadline](cursor-seek-path.md) on both
engines before this change.

Patch 0167 makes the first scan stream directly from the logical table.
At the second scan, the VM can copy up to 128 signed row IDs into a
temporary table. Larger inputs revert to the original scan. The cutoff
bounds both read-ahead and temporary storage. The planner considers only
a RIGHT or FULL join on a main database rowid table with no payload columns,
index scan, index hint or row security filter. The unmatched pass reopens
the original table. Each correlated invocation resets the scan counter.
Persistent reads still use the same Mako cursor and authority checks.

## Regression coverage

The initial plan assertion failed before the change. An early version
expected 12 predicate calls for a four-by-three join. SQLite 3.50.4
evaluated the predicate 15 times. It visits each right row again before
checking membership in the matched set during the unmatched pass.
The regression checks all 15 row IDs in order, including negative and zero
keys. It compares empty inputs, the 128- and 129-row cases, a correlated
query and statement counters with SQLite.

All 294 logical storage tests and all 1,544 cases in
`right-full-join-sqlite.sqltest` passed. The latter ran on the shared KV
model with the production SQL adapter. The installed Turso series
reconstructed tree `e5cb1e51dd55bc394a158ef2b2ec71e38a08b924`.

## Native and model results

The instrumented model counts alias reads and validations during the
query. Fixture import runs outside the query. The first fixture uses
`INTEGER PRIMARY KEY`. The second uses `INT PRIMARY KEY` and a separate
index. Counts are specific to these fixtures.

| Fixture | Reads before | Reads with 0167 | Checks before | Checks with 0167 |
| --- | ---: | ---: | ---: | ---: |
| Rowid alias | 161,503 | 11,534 | 240,045 | 30,087 |
| Separate index | 161,518 | 161,518 | 240,101 | 240,101 |

A 1,000-user reduction with the original rowid-alias schema and 11
products went from 21.62 to 6.94 seconds on Masstree and 23.07 to
8.11 seconds on RocksDB. These times include SQL setup. Both engines
passed the unchanged rowid-alias case with the original 10,000 users.
The runner reported 145.67 and 162.80 seconds including fixture import.
The 90-second limit applies to query execution. Both engines still
timed out on the separate-index case with 0167.

### Large matched-row index

Both engines passed `full-outer-join-spill` and
`full-outer-join-stress-matched-bits`. Both exceeded the same limit on
`right-and-full-join-with-a-large-matched-rows-index`, which creates two
tables, inserts 16,666 rows and runs three joins in one timed request.
The shared KV model passed the original case in 16.44 seconds.

A separate diagnostic ran four cumulative prefixes of that request with
a trailing `SELECT 1`. An initial label used the reserved word `setup`
and failed parsing. The renamed probes returned the expected rows.

| Through statement | Cumulative alias reads | Cumulative validations |
| --- | ---: | ---: |
| Both inserts | 88,211 | 0 |
| RIGHT JOIN | 118,228 | 63,327 |
| FULL JOIN | 148,245 | 153,321 |
| Filtered FULL JOIN | 178,262 | 214,079 |

The [manifest](right-rowids-logs.sha256) includes the model instrumentation,
source and command records, runners, failures and passing reruns.

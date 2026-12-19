# Bounding integrity scans in Mako

## Reproducer

The [single validation pass](rebuild-cost.md) eliminated redundant checks
but left all three 2,000-row planner cases over the Masstree deadline.
An isolated timed build of the SQL adapter measured the remaining work
inside the storage call. The diagnostic separates insertion, ANALYZE,
VACUUM and EXPLAIN into different calls. Its times exclude fixture creation
and transaction completion from the storage measurement.

| Rows | Storage seconds | Prefix scans | Seconds in those scans |
| ---: | ---: | ---: | ---: |
| 512 | 9.43 | 113 | 6.09 |
| 1,024 | 30.31 | 223 | 23.82 |

Masstree's catalog scan walks the requested range to collect dependencies.
Asking for just the next 16 objects with an upper bound at the end of
the namespace repeatedly visits the remaining suffix.

## Batches

The staged KV alias reader now offers a separate byte-limited batch call.
A batch ends before the first row that would exceed the byte budget.
An oversized first row returns an incomplete result that can be retried
with a larger budget. Only an empty batch means exhaustion. The original
exact row-limit scan and cursor APIs keep their existing behavior.

Active SQL aliases use up to 64 rows and 4 MiB per batch. This lets a
small-record scan consume a full native page. Other readers keep the
16-row default, including readers of legacy 1 MiB raw payloads. Integrity
checks verify the prefix and strict ordering on every continuation.

## Upper bounds

The integrity checker already keeps the expected object keys in order.
It now uses the 64th remaining key as an inclusive end when available in
the current prefix. The next interval always starts after the last key
actually returned. This includes every intervening key, even when a
private write, retired object or byte limit shortens the batch. With fewer
than 64 expected objects left, the scan continues to the end of the prefix.
Unconsumed references still fail validation. The provider's dependency
rules, transaction scope and wire format stay unchanged.

## Checks

The shared KV provider passed 14 tests and staging passed 57. A new
forward and reverse scan compares byte and row limits with the exact scan
over inserts, deletes and overwrites. The storage regression checks the
requested interval with 256 records and batches cut short at 31 rows.
It detects extra objects near a boundary and beyond the final expected
key. The full storage suite passed 96 tests and the adapter passed 68.
The [50-case model selection](rebuild-cost.md) passed in 17.41 seconds.
Strict Clippy passed on the focused targets.

Each native engine passed nine integrity and VACUUM tests and four
distributed histories covering split indexes, owner loss, migration
with a retained reader and recovered routes after restart.

| Native engine and scan | Preserve stats | Replace stats | Delete stats |
| --- | ---: | ---: | ---: |
| Masstree, larger batches | 87.39 s | 89.69 s | 89.78 s |
| RocksDB, larger batches | 76.08 s | 73.17 s | 74.36 s |
| Masstree, bounded intervals | 72.12 s | 72.35 s | 65.79 s |
| RocksDB, bounded intervals | 78.92 s | 77.46 s | 75.40 s |

The original SQL, 2,000-row fixtures and 90-second limit were unchanged.
Each time is one debug observation on a shared host. The bounded intervals
helped Masstree. RocksDB already passed these tests and showed no speedup.
The [evidence](integrity-pages-logs.sha256) includes the timed draft,
the batch-only run, the final inputs, logs, journals and runner identities.

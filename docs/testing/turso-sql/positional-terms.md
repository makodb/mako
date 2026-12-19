# Positional ORDER BY and GROUP BY terms

[Patch 0186](../../../dependencies/turso/0186-resolve-positional-sort-terms.patch)
reconstructs Turso commit `28107060da9e02d87ef5ca93656be10aa0f8bb8e`,
tree `06d8f5a6589950068c41ed91bf6a68a18b121bdf`. It addresses the
[positional references](predicate-collation.md#open-positional-references)
found while testing predicate collations.

## Results and errors

```sql
CREATE TABLE t(x);
INSERT INTO t VALUES(1),(3),(2),(3),(-1);
SELECT x, count(*) FROM t GROUP BY 0x1 ORDER BY 2 DESC, 1;
```

SQLite groups by the first result and sorts by descending count, then by
value. The old adapter treated the hexadecimal key as a constant and
returned a single group of five. The corrected output is `(3,2)`,
`(-1,1)`, `(1,1)`, `(2,1)`.

SQLite recognizes an integer position before applying unary signs.
Parentheses, digit separators, hexadecimal notation and outer COLLATE
operators preserve a position. A floating-point literal or an unsigned
token larger than 2,147,483,647 stays an ordinary expression. Compound
queries still require each ordinary sort expression to match an output.

| Query suffix on a one-column SELECT | SQLite result |
| --- | --- |
| `ORDER BY 1, 2` | Second term out of range, offset -1 |
| `ORDER BY 2, missing` | Unknown column missing |
| `ORDER BY 2, 0` | Second term out of range, offset of 0 |
| `GROUP BY 0 ORDER BY 2` | First ORDER BY term out of range, offset -1 |
| `UNION SELECT x FROM t ORDER BY (+2)` | First ORDER BY term out of range, offset of 2 |

The parser records UTF-8 integer token positions on sort and grouping
terms. The coordinates do not affect equality or serialization. A simple
SELECT resolves HAVING, ORDER BY and GROUP BY in that order. For each
list, zero, negative positions and values above 65,535 fail immediately.
Other positions are checked against the result width after the remaining
names resolve. A compound SELECT checks its width while examining the
first arm, before reporting an unmatched expression. Grouping errors
also distinguish references to window functions by position and by alias.

## Verification

Run the installed C comparison inside the prepared build container with

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures error-offset
```

The new modes use the production SQL adapter with the in-memory KV
backend and SQLite 3.50.4 as the reference. The preparation checks
compare primary and connection result codes, byte offsets, statement
tails and error text. Execution checks compare integer rows in order,
completion and finalization.

| New mode | Observations | Differences on 0185 | Differences on 0186 |
| --- | ---: | ---: | ---: |
| positions | 284 | 178 | 0 |
| group-keys | 120 | 99 | 0 |
| position-rows | 16 | 11 | 0 |

Of the 288 original differences, 45 changed the prepare result. The
draft also matched all 444 callback probes, including the 40 earlier
key-collation controls in probes 23 and 24. The first draft did not
compile due to a borrow across the parentheses check. Later drafts
exposed grouping, error priority and aliased window differences before
the final comparison passed.

The installed model passed 192 C cases with 13,706 observations and
32 depth controls with 20,870 observations. The 21-file SQL selection
passed all 513 cases without skips. The SQLite and PostgreSQL parsers
passed 50 and 264 tests respectively. Core passed 1,906 with nine
ignored. The SQL components passed 156 tests and strict Clippy passed
on the selected SQL, C API and KV targets. Dependency warnings remain.
Native engine qualification for these frontend changes is pending the
next integration checkpoint.

Building the SQL generator and simulator found a missing ZeroBlob arm in
the simulator's diagnostic row printer. [Patch 0187](../../../dependencies/turso/0187-format-simulator-lazy-blobs.patch)
formats a lazy blob as `zeroblob(n)` without materializing it. It
reconstructs Turso commit `0f4a9f260db554a04293e81b422ecb6db9f3a26b`,
tree `a2e231ab10a664d68ad8825a84d255d0f620f5d4`. Cargo check passed on both
tools and the targeted printer test passed with lengths zero and
4,294,967,295 alongside a two-byte materialized blob. This patch changes
only the simulator.

## Next transaction check

The [existing live-writer test](window-callbacks.md#open-compatibility-work)
was rerun with patch 0186 and the KV model. After an INSERT RETURNING
produces its first row, a second INSERT on the same connection returns
SQLITE_BUSY in all 24 modes. SQLite returns SQLITE_ROW or SQLITE_DONE.
After cleanup and reopen the adapter has one row and SQLite has two.
The modes vary explicit transactions, RETURNING on the second statement,
cleanup method and cleanup order. All 144 observations are retained.

The earlier prototype predates subsequent reader and schema changes.
Two direct patch checks failed. Reconstructing only its eight changed
Rust files from the recorded source and merging with the current tree
produced `sql-posref-port-03/writer.diff`, which passes `git apply --check`.
The change was applied only to the development checkout over patch 0187.
The resulting candidate matched all 24 admissions and all 64 independent
writer cases on the KV model. Of the 96 cases that finish the older
writer from a callback, 84 matched the pinned SQLite 3.50.4 build.

The other 12 use INSERT OR ABORT inside an explicit transaction. The
second statement inserts 3, then hits a duplicate 2. The pinned build
retains 3 after the error and commit. The candidate leaves only 0, 1
and 2. Its 304 observations across all 184 cases agree with the recorded
debug and release builds of the [upstream correction](window-callbacks.md#open-compatibility-work).
The 12 differences remain recorded as failures against the pin.

The candidate also passed 335 existing writer, BLOB, rollback and trace
cases with 2,823 observations on the KV model. It remains outside the
installed patch series. Preserve the
COMMIT guard, rollback epochs, BLOB ownership and retained readers when
qualifying it.

The [manifest](positional-terms-logs.sha256) records the input, patch,
log, probe and comparison hashes. Local `/build/logs/sql-posref-*.json`
records include commands and environment. Full SQLite compatibility and
recovery qualification remain open.

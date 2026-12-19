# Keyword and pattern APIs

Turso patch 0171 implements `sqlite3_keyword_count`, `sqlite3_keyword_name`,
`sqlite3_keyword_check`, `sqlite3_strglob` and `sqlite3_strlike`. It was
verified at commit `c31bc7866ed807883742c69430377f0725fede66`, tree
`025c2bde31507e588b56c38bd58cc25bde3d7e9e`.

The keyword list follows the public SQLite 3.50.4 enumeration of 147
names, including the order and byte lengths returned by the pinned
library. This list belongs to the C compatibility API. Turso's parser
also accepts dialect extensions. Check the list again when updating the
SQLite pin.

The SQL and C paths share an iterative matcher for SQLite UTF-8 units,
GLOB sets and wildcard runs. One saved retry position suffices, even
when the input contains many wildcards. The C functions distinguish a
literal mismatch from a failed wildcard search. They accept patterns
longer than the SQL limit. An SQL ESCAPE clause can disable a wildcard,
while the C interface preserves the wildcard precedence of SQLite's
standalone matcher.

## Evidence

The old model library failed to link the new fixture. The first build
attempt accessed a private VM module. The corrected build exposes just
the two matchers from the core. All 23 binding tests, binding Clippy,
1,905 core tests and 184 SQL cases passed. The core suite retained nine
ignored tests. The SQL cases ran on the production adapter over the
shared KV model.

A separate comparison against the pinned library found no differences
in 220,160 keyword checks, 649,198 LIKE checks or 647,866 GLOB checks.
It tested every single-byte substitution in every keyword, exhaustive
short patterns on selected alphabets and seeded malformed UTF-8 cases.
The candidate alone also matched and rejected inputs containing 100,000
wildcard segments without recursion.

The new fixture contributes 186 observations, including a statement
using SQL ESCAPE. The following totals include the selected controls.

| Provider | Cases | SQLite observations matched |
| --- | ---: | ---: |
| Shared KV model | 91 | 1,389 |
| Masstree | 45 | 974 |
| RocksDB | 45 | 974 |

Both C headers passed the C11 and C++17 signature checks. Both native
libraries exported 169 SQLite functions. The [inventory](c-api-symbols.md)
tracks subsequent updates. The [artifact manifest](string-utilities-logs.sha256)
covers the recorded inputs, failures and results.

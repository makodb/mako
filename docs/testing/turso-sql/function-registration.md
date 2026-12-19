# Application function registration

Patch 0156 adds `sqlite3_create_function` and `sqlite3_create_function16`.
The patched Turso commit is `c5c1d4e84ee52403834b89e3a14356fdc3a2b127`.
Replaying the series produced tree `9cfd4a2c6955fb36826bd60db989d6e772ed070a`.

The UTF-8 engine prefers UTF-8 callbacks. When only UTF-16 variants exist,
the most recently created encoding wins the tie. Replacing a definition
preserves its position. An explicit deletion can hide another encoding.
The binding retains a shared `SQLITE_ANY` owner until its final definition
is replaced or the database closes. A destructor can run SQL while the old
callback is still visible. The name conversion accepts unaligned UTF-16
and byte order marks. Database encoding and arbitrary invalid UTF-8 names
remain outside this check.

## Results against SQLite 3.50.4

| Selection | Cases | Matching observations |
| --- | ---: | ---: |
| KV model including both new suites | 43 | 3,413 |
| KV model collation registry and factory | 145 | 719 |
| Existing scalar and aggregate ownership and replacement tests | 6 | 189 |
| RocksDB | 24 | 275 |
| Masstree | 24 | 275 |

Each native run covers the eight new cases (83 observations) and sixteen
existing UTF-16 preparation cases. The five name modes check UTF-8, native
UTF-16, both byte orders with a mark and unaligned input. They exercise
Unicode names, the 255-byte limit, scalar and aggregate calls, invalid
registrations, deletion and active statements. Three preference modes test
overload selection, shared ownership and destructor reentry. Injecting an
allocation failure during name conversion preserves the original function.

Strict C11 and C++17 header checks passed. Comparing the fixture manifest
with the Rust selection found sixteen omitted preparation modes, now included.
The two lists agree on 1,064 modes. Only the selections above ran here.
The [symbol inventory](c-api-symbols.md) records the remaining API gaps.

## Reproduction and failures

Use [build_capi_fixtures.py](../../../scripts/sql/build_capi_fixtures.py)
with `--suite function-names --suite function-encoding` against the model
first. Add `--suite prepare16 --suite prepare16-bounds` for native comparison
with [run_capi_fixtures.py](../../../scripts/sql/run_capi_fixtures.py).

The [manifest](function-registration-logs.sha256) includes the initial
link failure, the old binding's early destructor calls, and two development
runs that refined a reentry test and exposed reversed destructor order.
The final test checks the order before closing the connection. An initial
component build reused a standalone Turso archive from a shared Cargo
directory. Setting aside that generated archive allowed the unchanged code
to pass all 153 SQL components and four selected frontend tests.

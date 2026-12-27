# SQLite formal verification record

The [specification guide](../../../sql/verification/README.md) describes the
135 SQLite and 14 native Mako contracts, assumptions and storage refinement. Run the verification from
the repository root inside the build container.

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh formal
```

The [driver](../../../scripts/sql/verify_spec.py) takes a private copy of the
inputs, checks application coverage against both [audience](c-api-audience.tsv)
and [symbol](c-api-symbols.tsv) inventories, and verifies the entire
[composition target](../../../sql/verification/verify.rs). It checks the
per-function results and the repository's Verus trust-site scan. The inventory
is a checked-in snapshot. Refresh it using the
[ABI inventory procedure](c-api-symbols.md#reproducing-the-inventory) when
changing exports. The formal check does not load either native library.

## Recorded checks

| Check | Result |
| --- | --- |
| Both engine inventories | 135 distinct application contracts, 9 unsupported |
| Full Verus run | 288 verified, 0 errors |
| Named functions checked individually in that run | 214 |
| Shared production functions included above | 48 |
| Isolated semantic mutations | All 28 rejected |
| `bash ci/sql.sh dev` on the KV mock | 173 tests passed |
| `cargo test --locked --manifest-path crates/Cargo.toml -p mako-sql-storage` | 99 tests passed |
| Shared KV including staged transactions | 87 tests passed |
| Clippy on the four modified crates | Passed |
| Native RocksDB selection | 15 passed |
| Native Masstree selection | 15 passed |
| Standalone C consumer | 520 observations passed on each production library |

The Verus total also includes production protocol checks, constants and
termination obligations. Several API functions share a proof. Contract count
measures the documented application surface. It does not give a count of
individually verified C implementations.

Each run writes fresh logs and a `spec/report.json` below
`$SQL_BUILD_DIR/runs/`. The report lists each function's prototype, area,
module and line for SQLite, native entry points, excluded names,
production functions, source digests, tool versions, named checks and
rejected mutations. The gate requires Rust 1.97.1 and Verus
`0.2026.08.02.b677dd5`. A separate coverage check on temporary inputs detected
a removed name, duplicate name, an unsupported name and an added assumption.

| Module | Deliberate regressions rejected by the gate |
| --- | --- |
| Connection | Make deferred close fail with outstanding handles |
| Statements | Erase bindings on reset |
| Utilities | Leave the old allocation live after realloc |
| Transfer | Publish an incomplete backup |
| Rowid | Drop the sign-bit transformation |
| Storage | Reverse the NULL exception for a unique index |
| Refinement | Drop the new index entry, create tombstones for untouched absent rows |
| Transaction | Retain a stale cursor after failed admission, discard the rollback target |
| Journal | Keep a key that was absent before the write |
| Protocol | Publish the original image on commit, resolve uncertainty with a different attempt |
| Production C adapter | Admit committed failure for resolution, emit an embedded zero, remove another owner, return the wrong error number |
| Production KV | Misclassify an unknown reply, lose cleanup authority, drop the rollback target, overwrite the first poison |
| Production trees | Skip undo after failure, reverse the equal-key search condition, reuse a root number |
| Production session | Drop a prefix boundary, discard the rollback target, abort a retaining commit, fail to fence a committed failure |

Each mutation uses an isolated temporary copy. It requires
a failing proof of the selected property. A syntax error, resource failure
or expired deadline fails the gate.

## Native histories and production checks

Run the focused native selection after installing the pinned frontend and
configuring the native storage linker as for the SQL adapter tests.

```sh
SQL_BUILD_DIR=/build SQL_STORAGE_ENGINE=rocksdb bash ci/sql.sh formal-native
SQL_BUILD_DIR=/build SQL_STORAGE_ENGINE=masstree bash ci/sql.sh formal-native
```

Each engine runs four C API histories, eight SQL session histories and
three distributed recovery histories. Each case has its own process.
The cases cover retained statement ownership after unregister, read-only
catalogs, shared runtime lifetime, uncertain resolution, failed index builds,
conflicting inserts, savepoints, retained cursors, restart and rollback.
Recovery cases crash an index participant before prepare, lose delivery
after prepare and resolve an uncertain open using its original identity.

The separate `standalone_c_application_uses_the_production_shared_library`
test used the C11 consumer from the `capi` mode with the pinned SQLite
header, an isolated runtime configuration and the production shared library
for each engine. The test checked the exact observation count, all pass
flags and the deferred-close ownership marker. Inspecting the two libraries
with `nm -D --defined-only` found all 14 native functions, all 135 in-scope
SQLite exports and none of the nine exclusions. These checks cover the
standalone consumer only. The full C fixture matrix is a separate gate.

The [production verification map](../../../sql/verification/README.md#production-implementation)
lists the shared functions. The driver also checks every native name in the
header, C entry points and formal model, verifies the numeric error and
outcome constants and checks the Cargo module declarations and selected
adapter call sites. Seven isolated source checks detected a changed enum,
renamed declaration, removed native contract, redirected proof import,
disconnected call, removed Cargo module and inserted assumption.
The driver checks inputs again before writing its report.

The following commands reproduce the non-native tests in the build
container with the development frontend and pinned SQLite oracle installed.

```sh
cargo test --locked --manifest-path crates/Cargo.toml -p mako-kv -p mako-sql-storage -- --test-threads=1
cargo clippy --locked --manifest-path crates/Cargo.toml -p mako-kv -p mako-sql-storage --all-targets --no-deps -- -D warnings
SQL_BUILD_DIR=/build bash ci/sql.sh dev
cargo clippy --locked --manifest-path sql/Cargo.toml -p mako-sql -p mako-sql-capi --no-default-features --lib --tests --no-deps -- -D warnings
```

## Two observed implementation differences

The [C probe](../../../sql/verification/probe.c) registers an allow-all authorizer
and requests `SELECT NULL AS a, 'NULL' AS b`. It compares the same calls through
SQLite 3.50.4 and the Mako adapter over a fresh, registered KV mock catalog.

| Observation | Reference | Mako |
| --- | --- | --- |
| `sqlite3_set_authorizer` | `SQLITE_OK` | `SQLITE_ERROR` |
| `sqlite3_get_table` first data cell | Null pointer | Text `NULL` |
| Second data cell | Text `NULL` | Text `NULL` |

The [connection contract](../../../sql/verification/connection.md) records
the current refusal. Applications cannot use this hook for access control.
The [statement contract](../../../sql/verification/statements.md) preserves
the distinction in `flattened`. The frontend's `sqlite_get_table_cb` currently
allocates the string `"NULL"` for a null value. This violates that contract.
Neither difference is among the nine unexported functions.

Reproduce after preparing the [development frontend](../../../sql/README.md)
and the pinned shared reference library. The probe exits 0 for agreement, 1
for a fixture or call failure, and 2 for a detected difference.

```sh
export SQL_BUILD_DIR=/build CARGO_TARGET_DIR=/build/target
cargo build --locked --manifest-path sql/Cargo.toml -p mako-sql-capi \
    --no-default-features --example c_fixture_model
oracle="$SQL_BUILD_DIR/sqlite-oracle"
model="$CARGO_TARGET_DIR/debug/examples"
cc -std=c11 -Wall -Wextra -Werror sql/verification/probe.c \
    -I"$oracle" -L"$oracle" -Wl,-rpath,"$oracle" -lsqlite3 -o /build/probe-reference
cc -std=c11 -Wall -Wextra -Werror -DMAKO_MODEL sql/verification/probe.c \
    -Ibuild_sql/turso/bindings/c/include -L"$model" -Wl,-rpath,"$model" \
    -lc_fixture_model -o /build/probe-model
/build/probe-reference
/build/probe-model
```

The recorded probe exits were 0 and 2. Run it independently of the formal
check. The probe describes two particular runtime paths. Other API behavior,
native faults and the [original SQLite suite](sqlite-tcl.md) have separate
coverage and remaining work.

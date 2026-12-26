# SQLite formal verification record

The [specification guide](../../../sql/verification/README.md) describes the
135 contracts, assumptions and storage refinement. Run the verification from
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
| Full Verus run | 178 verified, 0 errors |
| Named SQL proof and harness functions in that run | 125 |
| Isolated semantic mutations | All 13 rejected |
| `bash ci/sql.sh dev` on the KV mock | 164 tests passed |
| `cargo test --locked --manifest-path crates/Cargo.toml -p mako-sql-storage` | 97 tests passed |
| Storage Clippy with `--all-targets -- -D warnings` | Passed |

The Verus total also includes production protocol checks, constants and
termination obligations. Several API functions share a proof. Contract count
measures the documented application surface. It does not give a count of
individually verified C implementations.

Each run writes fresh logs and a `spec/report.json` below
`$SQL_BUILD_DIR/runs/`. The report lists each function's prototype, area,
module and line, excluded names, source digests, tool versions, named checks
and rejected mutations. The gate requires Rust 1.97.1 and Verus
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

The driver applies one mutation at a time to a temporary copy. It requires
a failing proof of the selected property. A syntax error, resource failure
or expired deadline fails the gate.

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

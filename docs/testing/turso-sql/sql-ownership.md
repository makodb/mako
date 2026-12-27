# SQL table ownership and native engine reopen

SQL storage now requires an explicit `access: sql` table configuration. Existing
JSON/YAML configs default to `raw`. `Backend::begin_sql(table)` admits the same
affine Mako transaction used by the KV API, scoped to that SQL-owned physical
table. The SQL adapter retains the original backend for resource lifetime and
outcome resolution. Providers without this capability refuse it before work.

Ordinary KV sessions and their exported read views reject SQL tables. SQL
sessions and their exported readers reject every other physical table. Rocks
enumerates only raw column families and requires a raw `default` family before
starting storage. The gateway checks both route discovery and supplied targets.
Configuration cannot seed SQL tables with ordinary initial rows.

These checks enforce API ownership. They do not authenticate privileged code
that deliberately invokes SQL storage admission or private participant RPCs.
Administrative migration and replication still move the underlying objects.
No global byte prefix is reserved in raw tables. Existing binary keys, including
bytes resembling SQL object keys, remain ordinary application data there.

## Durable configuration

`TableSpec` has a public `access` field. Existing Rust constructors explicitly
select its raw default. Its human-readable representation includes that field.
The binary representation retains the original five fields and the original
placement discriminants for raw tables. Additional placement discriminants
encode SQL ownership. This preserves raw storage and manager identity bytes;
old binary readers reject SQL roles instead of interpreting them as raw tables.

The role therefore participates in the existing durable schema identity. A
native test initializes SQL storage, closes its backend, and confirms that
reopening the same files with raw ownership fails the identity check. SQL
ownership is currently valid for governed/static raw-coordinate tables, not
warehouse or locally replicated reference tables.

## Histories

The native SQL suite passed its original ten histories and four new histories,
plus the child-process entry point. A separately added namespace history also
passed, for 16 distinct cases in the final source. The new cases establish:

- Ordinary KV get/put/delete/scan and retained-reader calls cannot access SQL
  objects. A SQL-scoped session cannot escape into an ordinary table.
- Gateway lookup by name/ID and a supplied SQL target are rejected. SQL data
  remains intact, and SQL-like binary keys in a raw table remain readable.
- SQL initialization on a raw table fails before allocating a transaction or
  writing metadata.
- Two logical namespaces in one SQL-owned table have independent catalogs,
  records, indexes and drop/recreate behavior.
- Both Mako engines can stop and reopen while retaining committed table/index
  definitions, row changes and ALTER TABLE defaults. Rolled-back deletion,
  index drop and catalog creation remain absent. Uniqueness and new writes
  still work after recovery.
- Removing SQL ownership on reopen is rejected by durable identity validation.

The engine-reopen case closes the embedded owner normally and restarts its peer.
It is not a crash-during-commit or Raft-failover qualification. SQL crash,
migration, failover and Masstree retained-read histories remain open.

Two Rocks regressions additionally check that SQL tables are absent from column
families, raw and SQL storage coexist through reopen, and a SQL-owned table named
`default` cannot satisfy Rocks' startup requirement. Two schema cases compare
raw binary encodings to the old structure, verify old-reader rejection of SQL
roles, check JSON defaults/round trips, and reject unsupported placement modes.

## Qualification

Qualification uses the 39-input manifest `logs/sql-ownership-source-03.json`
under `/var/tmp/mako-turso-sql-build`. Native SQL cases, all 46 shared KV
histories, strict all-target SQL Clippy and strict shared all-target Clippy
passed. The shared check includes KV, runtime, Rocks and workload packages with
both physical engine implementations enabled.

The first shared compile found five migration test constructors without the new
field. Those fixtures now select raw ownership explicitly. Its feature selection
also exposed an existing conditional import warning in the transaction process
tests; the rerun uses the production replication feature. No lint was suppressed.
The first log is preserved. These fixture-only changes do not alter the sources
exercised by the already completed SQL/KV/upper checks.

All 89 upper stages passed in 216.175 seconds under the unchanged 300-second
limit. The report is `mako-upper/upper/runs/20261129T130507-l6y6abii/report.json`.
All 327 recorded upper inputs matched after the run. The 37 original checkpoint
inputs also matched before adding the corrected migration fixture to the final
manifest. A subsequent Rocks run found that the separately launched
`mako_manager` executable still used the old schema decoder. It rejected the new
config's `access` field before readiness. The executable is now rebuilt from
this source before the full Rocks rerun. The failure log and Rocks data directory
were preserved. The pre-existing manager fixture deleted its own failed config;
its cleanup now preserves that directory during unwinding. No production code
changed to accommodate the stale binary.

The full Rocks rerun passed all 32 cases. Both schema cases passed. The ordinary
SQL native library build passed without test hooks, and final shared all-target
Clippy passed after the fixture cleanup change. Affected-file formatting and
`git diff --check` passed. All 39 final checkpoint inputs matched after the runs.
Source and log hashes are in [sql-ownership-logs.sha256](sql-ownership-logs.sha256).

Commands ran inside the build container with Rust 1.97.1:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8
export MAKO_SQLITE_ORACLE=/build/sqlite-oracle/sqlite3
python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
  --package mako-sql --features test-hooks --test native
python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
  --package mako-sql --features test-hooks --test native \
  --case separate_sql_namespaces_keep_catalogs_and_records_independent
python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
  --package mako-sql --features test-hooks --test kv_contract
cargo build --locked --manifest-path crates/Cargo.toml -p mako-runtime \
  --features logging,rocksdb-engine --bin mako_manager
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-rocksdb --features native-fixtures --test native
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-runtime --features logging,rocksdb-engine --lib \
  --case migration::table_spec::tests::raw_table_schema_keeps_legacy_bytes_and_sql_requires_a_new_reader \
  --case migration::table_spec::tests::old_json_defaults_to_raw_and_sql_role_round_trips
cargo build --locked --manifest-path sql/Cargo.toml -p mako-sql --features native --lib
cargo clippy --locked --manifest-path sql/Cargo.toml -p mako-sql \
  --features test-hooks --all-targets --no-deps -- -D warnings
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
```

The shared Clippy command selects `mako-kv`, `mako-runtime`, `mako-rocksdb` and
`mako-workloads`, all targets, with runtime replication/Rocks, workload native
storage/logging, Rocks native fixtures and KV test hooks. It uses the existing
native Masstree archive and libc++ configuration. Mainline was fetched and
remained `f5726dcfb5720d55e41345dfd86d84a00fbc9709`.

The next checkpoint will test unique-index races, concurrent catalog changes
and prepared statements across schema changes. Completed-view write upgrades,
strong transaction modes, SQL crash recovery and the wider compatibility
inventory remain required.

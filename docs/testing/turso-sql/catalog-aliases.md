# Catalog alias transaction checkpoint

The RocksDB transaction component can bind independent catalog views to one
existing STO frame and locally adopt one as a writer. This is a prerequisite
for SQLite ATTACH behavior. Runtime writer routing and distributed adoption
certification are still required. Masstree does not yet expose the same alias
transaction operations.

## Ownership and admission

`Transaction::bind_catalog_view` retains a bounded native view. Distinct
captures of the same table and prefix remain independent; clones of a capture
reuse its alias. A handle belongs to one transaction, and binding is bounded by
the existing 128-view budget. The caller must already have certified the
distributed cut and must retain routing and transaction authority.

`adopt_catalog_writer` checks the catalog publication marker and pending native
writers. A changed snapshot returns `SnapshotChanged`; a pending writer or a
second writable alias of an overlapping scope returns `WriterBusy`. These
refusals leave the original observations and other aliases intact. Local
admission is not a distributed writer certificate.

Alias-specific row and range items live in the original STO resource. The alias
handle retains a view and admission state, with no separate row ledger. A
read-only alias validates its retained view's lifetime. Writer adoption
activates native row and absence validation for that alias's existing and later
observations. An old read-only alias can coexist with a newer writable alias.

Every physical row uses its original native lock identity and exact shared
lock object. All writable scans share one physical scanner lock. Their
predicates use catalog publication generations, so a commit to another catalog
does not stale the scan. The physical scanner is still conservative across the
database. Ordinary KV scans retain their original global predicate even when a
catalog scan already requested that lock. Ordinary KV reads remain required;
overlapping ordinary and alias writes are refused before effects.

Writes, private scan overlays, sealed redo and installation checks all derive
from STO-owned intents. Reads retain their original row timestamps, including
tombstones. Range dependencies include tombstones and rows omitted by the page
limit. Key scope, row count and byte limits apply before returning results.
Rollback discards private intents. Abandoning submitted writes fences the
database, and checkpoint replacement invalidates old aliases.

## Qualification

The isolated RocksDB gate passes 81 native cases in fresh processes, including
21 new alias histories. Strict Clippy passes with default features and with
`test-hooks`. The record at
`/build/logs/sql-catalog-transactions-rocks-qualified-01.json` binds the results
to 196 source inputs, the RocksDB archive, test binaries and logs. The small
development fixture compile failure is retained separately.

The new histories cover stale refusal followed by a successful newer alias,
independent overlays, read-only completion after publication, disjoint point
writers, several writable catalog scans in one frame, native lock contention,
positive and negative dependencies, phantoms, rollback, retained ordinary KV
dependencies, bounded access, reopening, checkpoint replacement and abandoned
submitted work.

These are native component results. They do not qualify SQLite ATTACH,
distributed writer adoption, or the Masstree implementation. The SQLite
reference histories remain the expected frontend behavior.

Run this component gate inside the development container:

```sh
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package sto-rocksdb --features test-hooks --timeout 600
cargo clippy --locked --manifest-path crates/Cargo.toml -p sto-rocksdb \
  --all-targets --no-deps -- -D warnings
cargo clippy --locked --manifest-path crates/Cargo.toml -p sto-rocksdb \
  --features test-hooks --all-targets --no-deps -- -D warnings
```

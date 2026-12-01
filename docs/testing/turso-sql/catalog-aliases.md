# Catalog alias transaction checkpoint

Both transaction components can bind independent catalog views to one existing
STO frame and locally adopt one as a writer. This is a prerequisite
for SQLite ATTACH behavior. Runtime writer routing and distributed adoption
certification are still required.

## Ownership and admission

RocksDB's `Transaction::bind_catalog_view` and Masstree's
`Participant::bind_catalog_view` retain a bounded native view. Distinct
captures of the same table and prefix remain independent; clones of a capture
reuse its alias. A handle belongs to one transaction, and binding is bounded by
the existing 128-view budget. The caller must already have certified the
distributed cut and must retain routing and transaction authority.

`adopt_catalog_writer` checks the catalog publication marker and pending native
writers. A changed snapshot returns `SnapshotChanged`; a pending writer or a
second writable alias of an overlapping scope returns `WriterBusy`. These
refusals leave the original observations and other aliases intact. Local
admission is not a distributed writer certificate.

Alias-specific row and range items live in the original STO frame. The alias
handle retains a view and admission state, with no separate row ledger. A
read-only alias validates its retained view's lifetime. Writer adoption
activates native row and absence validation for that alias's existing and later
observations. An old read-only alias can coexist with a newer writable alias.

Every physical row uses its original native lock identity. On RocksDB, all
writable scans share one physical scanner lock and exact shared lock object. Their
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
RocksDB database, and checkpoint replacement invalidates its old aliases.

## Masstree ownership

Masstree keeps every write in the original native Row item. The existing
injective direct-lock contract, native row locks, retained participant phases,
redo enumeration and installation continue to use that item. A third Table
resource holds only bounded alias bindings and point/range observations. It
does not stage writes or acquire locks. The original absence and row resources
remain responsible for ordinary KV operations.

Read-only points retain native value handles at their physical cut. Adoption
activates their original row version or exact absence predicate. Writable
points obtain private values from canonical intents while retaining the base
timestamp. Writable scans walk native rows and overlay canonical intents in
their scope; read-only scans ignore those private values. The scan walks the
full requested interval for its HLC dependency, including omitted rows and
tombstones, within the native chunk and physical-record budgets.

Scoped scan validation requires unchanged publication and no foreign writers.
The owner comes from STO's final validation context. Its count is sampled with
the total count under the same catalog registry lock. Execution revalidation
has no owner context and grants no exemption. Ordinary native leaf predicates
remain required independently. Existing locks in another catalog do not stale
an alias scan; an unpublished foreign writer in the scanned catalog does.

All ordinary mutation entry points reject overlap with an adopted alias before
effects, including replay and tombstones. Frame and table identity prevent a
handle from authorizing another transaction. The wrapper retains aliases across
participant suspension and releases its bindings on completion. Retained
caller handles continue to hold their pins until dropped. Abandoning an
installed participant preserves the native publication and fences its worker.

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

These RocksDB results do not qualify SQLite ATTACH or distributed writer
adoption. The SQLite reference histories remain the expected frontend behavior.

The next storage contract records an optional native `OwnerId` in the existing
catalog writer reservation. `Pin::facts_for_owner` samples total publication
facts and the owner's reservation count under one registry lock. It includes
locks that predate capture and retains them through installation and physical
cleanup. Untagged writers remain foreign to every owner. Publication generations
still include every effective write. Ordinary view certification and writer
adoption continue to require the original zero-writer facts.

Masstree guards and borrowed lock tickets now register their actual native
owner. The wrapper accepts the same unencoded owner ID as native row locking and
checks the global fence around the sample. Masstree alias scan predicates
obtain the owner from STO's validation context. These facts do not grant lock
authority or replace native point and absence checks.

`/build/logs/sql-catalog-owner-qualified-01.json` binds this candidate's 196
inputs and both native archives to 148 default and 177 protocol-enabled core
tests, 81 RocksDB, 66 Masstree and 37 wrapper cases. All strict Clippy checks
pass. Four new core tests and three native tests cover scoped ownership,
preexisting locks, untagged writers, cancellation, physical installation,
cleanup, borrowed tickets, checked owner tags and unknown outcomes. The initial
development core filter selected zero tests and is not counted; both complete
core suites execute the new cases.

The Masstree alias gate passes 69 native and 61 wrapper cases in fresh processes,
strict Clippy for both packages, and four ownership compile-fail doctests.
`/build/logs/sql-catalog-transactions-masstree-qualified-01.json` binds the
results to 200 source inputs, the native archive and test binaries. There are
27 new histories: three low-level cases and 24 wrapper cases. They cover local
and heterogeneous commit, retained participants, old/fresh aliases, stale
refusal, own and foreign locks, phantom and ABA conflicts, late first reads,
private scans, canonical redo/replay, rollback, unknown outcomes, bounded
arguments, cross-frame handles and pin capacity.

The full-capacity development test found that completed protocol state retained
aliases until the next transaction began. Completion now clears that state,
and the unchanged capacity test passes without beginning another transaction.
Initial compile and Clippy failures are preserved in the development logs.
These results establish native alias operations only. Storage writer adapters,
distributed admission, shared-KV routing and Turso ATTACH remain the next work.

Existing callers also pass on these sources: ten Masstree storage cases and
16 runtime catalog-view histories, with strict storage-adapter Clippy.
`/build/logs/sql-catalog-masstree-runtime-qualified-01.json` binds 330 source
inputs and those binaries. The driver initially expected only the five storage
library cases; the full package also ran its five integration cases. Its count
was corrected to ten and the unchanged passing result retained before runtime
qualification continued. These histories exercise existing runtime reads;
they do not exercise the future distributed writer-adoption protocol.

Run this component gate inside the development container:

```sh
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package sto-rocksdb --features test-hooks --timeout 600
cargo clippy --locked --manifest-path crates/Cargo.toml -p sto-rocksdb \
  --all-targets --no-deps -- -D warnings
cargo clippy --locked --manifest-path crates/Cargo.toml -p sto-rocksdb \
  --features test-hooks --all-targets --no-deps -- -D warnings
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package sto-masstree --timeout 600
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package sto-masstree-api --timeout 600
cargo clippy --locked --manifest-path crates/Cargo.toml \
  -p sto-masstree -p sto-masstree-api --all-targets --no-deps -- -D warnings
cargo test --locked --manifest-path crates/Cargo.toml \
  -p sto-masstree -p sto-masstree-api --doc
```

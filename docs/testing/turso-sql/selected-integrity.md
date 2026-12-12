# Selected-table integrity checks

Status: the storage operation passes all 55 package tests and strict Clippy.
The frontend draft passes all 191 logical-model tests. The isolated Mako adapter
passes 12 targeted native cases across RocksDB and Masstree. Its first strict
lint run reports one needless borrow in a new test; a fresh provider copy fixes
that test and is undergoing wider qualification.

ALTER CHECK validation uses a table-specific `quick_check` helper. The tracing
draft originally passed that table's roots to the existing logical integrity
operation. That operation requires the complete catalog. The logical model
asserted on three stored trees versus one supplied root, then aborted during
cleanup of the poisoned model lock. Mako's storage implementation also requires
the catalog tree and checks ownership across the entire database.

The correction gives these operations separate contracts:

| Operation | Scope |
|---|---|
| `integrity_check` | All live roots, object ownership, retired generations, namespace controls and the global allocation ledger |
| `integrity_check_selected` | Supplied live trees and indexes, their records, key order, reachable objects and byte counts |

The selected operation rejects invalid or duplicate roots, incorrect tree
kinds, missing nodes, orphaned objects, and garbage collection of a selected
live generation. It preserves the existing traversal and reference limits.
It does not inspect unrelated trees or compare selected allocations with the
whole-database ledger. Backend and record/comparison errors propagate without
being reported as corruption or a clean result.

The frontend dispatches partial integrity opcodes to the new logical method.
Its default implementation returns an unsupported-operation error. Backends
must implement the selected contract explicitly. The model retains its
complete-root assertion for full checks and implements the selected operation
separately.

The root storage change adds five tests. They cover selected and retired
generations, an unrelated corrupt tree, missing and orphaned objects, wrong
byte counts, invalid roots, live-generation retirement, and record/comparison
errors. The existing complete-catalog tests still pass, including rejection
of incomplete root descriptions.

| Local evidence record | Result |
|---|---|
| `sql-logical-trace-model-baseline-01.json` | Preserved original model abort and the separate missing catalog callback |
| `sql-logical-trace-model-remainder-01.json` | Abort reproduces in a fresh process; all 17 unrun cases pass |
| `sql-selected-integrity-storage-before-01.json` | Ten existing full integrity tests pass before the storage extension |
| `sql-selected-integrity-storage-after-01.json` | All 55 storage tests and strict owned lint pass; source unchanged |
| `sql-logical-selected-integrity-edit-01.json` | Preserves the frontend and model before adding separate partial dispatch |
| `sql-logical-selected-integrity-model-after-01.json` | All 191 logical-model tests pass, including the original abort case |

The isolated adapter now routes the selected callback to the storage operation.
Three native cases first fail because the default callback is unsupported.
After routing, both engines pass all five integrity tests plus the existing
WITHOUT ROWID schema-rollback case. The added cases cover private writes,
retained readers, successful and failed ALTER CHECK validation, unrelated data,
and selected healthy trees when another tree is damaged. Existing full checks
still report that damage.

The first after run retains a failed overall qualification because strict lint
finds one needless borrow in the new setup statement on both engines. A fresh
provider copy removes that borrow without changing production code. Its wider
209-case-per-engine run includes these six native cases and strict owned lint.
The adapter and frontend remain isolated until combined qualification finishes.

| Additional local evidence | Result |
|---|---|
| `sql-selected-integrity-native-before-01.json` | Three expected unsupported-callback failures, source unchanged |
| `sql-selected-integrity-provider-edit-01.json` | Adapter dispatch and owned formatting, before sources retained |
| `sql-selected-integrity-native-after-01.json` | All 12 behavior cases pass; two strict lint failures retained |
| `sql-trace-native-fixtures-preparation-02.json` | Fresh provider fixes the test borrow and adds existing trace fixtures |


The [evidence manifest](selected-integrity-logs.sha256) records these terminal
results and source captures.

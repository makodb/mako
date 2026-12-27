# Mako Cloud compatibility qualification

Qualified on 2026-11-29 in `mako-build:merge`, Rust 1.97.1, with 32 build/proof workers.
Native cases ran one per fresh process. Both working trees include their actual
uncommitted source changes; the companion Cloud report records modified-file hashes.
Earlier HLC/snapshot work was present and retained.

| Check | Result | Evidence |
| --- | --- | --- |
| Native facade: RocksDB, Masstree, Raft, migration, restart, large values, paged scans | 37 passed | `native-all-3.log.gz` |
| RocksDB transaction component with failure hooks | 29 passed | `sto-rocks-hooks-2.log.gz` |
| Engine-free upper scenarios | 227 passed | `upper/report.json` |
| Verus positives and semantic negative controls | 1,609 verified; 35 controls rejected | `upper/`, `upper-2.log.gz` |
| Upper wall time | 237.45 seconds, 32 CPUs | `upper/report.json` |
| Strict Clippy for six affected engine packages | Passed | `clippy-2.log.gz` |
| Component accounting | Current | `inventory-1.log.gz` |

The companion `mako-cloud/docs/evidence/mako-engine-compatibility.json` records
146 storage/document/sync cases, 148 service cases, final health-probe coverage,
28 CLI/console unit cases, 25 retirement/admission cases, and one browser case.
Workspace checks, strict storage/control-service lint, generated API, TypeScript,
OpenSpec, traceability and deployment asset validators passed.

Direct RocksDB supports 1 MiB keys, 16 MiB values, 10,000-operation batches and
paged raw scans without an aggregate range cap. The encoded prepare still has
a 32 MiB budget. Native Masstree keeps its 1 KiB key limit. Cloud standalone reads
use fresh read-only HLC views; conditional writes retain OCC+2PC certification.
Uncertain commits resolve by identity and never authorize blind body replay.

Physical RocksDB and SQLite backup/restore APIs, jobs and client controls are
retired. No public checkpoint-export API was added. Internal Raft snapshots,
Masstree materialization and SQLite WAL checkpoints remain required.

This qualifies development compatibility. No performance/soak campaign, release
publication or live deployment was run. Old Cloud format-1 volumes require a
stopped-owner offline layout transition. Retained native RocksDB performance
and release reports cannot qualify the new Mako engine.

Numbered failed logs are retained. Corrections include Masstree batch capacity,
long-key rejection boundaries, Cloud volume-symlink/permission checks, point-read
contention and retired client/deployment controls. Proof oracles were preserved.

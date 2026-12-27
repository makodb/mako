# Unified HLC qualification

The distributed path uses the existing 16-byte `MakoTimestamp` and carries the
application epoch separately. User key/value bytes retain native RocksDB layout.
Old Mako scalar metadata is rejected. This change does not implement snapshot
handles or a closed timestamp boundary.

All builds, tests and proofs ran in the configured container, based on
`f5726dcfb5720d55e41345dfd86d84a00fbc9709`. `results.json` records changed source
hashes and uncompressed log hashes. The unrelated dirty Lion submodule was left
untouched. No source or documentation edits occurred during a running check.

| Check | Result |
|---|---|
| Core, datatype and model suites, including compile-fail tests and doctests | 452 passed |
| Native Masstree components plus both runtime storage contract adapters | 50 passed in fresh processes |
| Isolated `sto-rocksdb --all-targets --features test-hooks` | 27 passed |
| Runtime library, coordinator, participant, process, migration, materialization, log, checkpoint and local RocksDB suites | 79 passed in fresh processes |
| RocksDB-compatible API native suite | 33 passed in fresh processes |
| Final coordinator and RocksDB local recovery checks | 8 passed in fresh processes |
| Upper protocol gate, 32 CPUs | 223 scenarios, 1,609 verification checks, 35 semantic negative controls; 172.436 seconds |
| Strict Clippy, all targets of nine affected packages | Passed |
| Isolated Masstree Cargo dependency audit and native source audit | Passed |
| Native UBSan, Masstree transaction component | 48 passed in fresh processes |

The upper gate retains its exact input hashes, proof logs and negative controls
under `upper/`. It preceded the final bootstrap-HLC admission guard and source
cleanup. The final 452-case core suite, eight runtime rechecks and strict Clippy
ran after those changes. Verified admission modules did not change after the
successful proof run. The historical scalar coordinator remains a separate
proof regression; it is not a production timestamp allocator or format reader.

New checks exercise high physical/logical/origin bits, epoch independence,
rollback, logical carry, concurrent allocation, exhaustion, malformed wire
metadata, rejected scalar metadata, tombstones, checkpoint persistence and
journal-only recovery in a fresh process. Existing tests cover native RocksDB
adoption, mixed-engine operation, migration, scans, local/Raft restart and
replication. The native history oracle caught an aggregate initialization bug
while the ABI was being widened; its assertions were preserved.

UBSan used a fresh `MASSTREE_TX` native archive with `MAKO_UBSAN=ON`, Clang 22,
and a separate Cargo target linked with `-fsanitize=undefined`. The checked-in
Masstree suppressions were unchanged, with `halt_on_error=1`. This is native
component coverage; it is not the full repository sanitizer campaign. ASan,
TSan and performance benchmarks were not run. The timestamp and retention
metadata increase the native row header from 96 to 136 bytes while preserving
the first cache line for the OCC word, latch and inline value.

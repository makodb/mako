# Masstree engine and transaction adapter

Completed on November 28, 2026. See the
[qualification record](../testing/masstree-two-components/README.md).

Keep two independently tested components with a single Rust/C++ boundary:
the Masstree engine, including its native support, and the transaction adapter,
including native rows and their thin Rust bindings. Keep Distributed STO's
read/write set and protocol ownership unchanged.

1. Move transactional row bindings/tests out of the generic Rust engine crate.
   Give the adapter a narrow, documented native-handle interface. Keep index
   observations in the engine contract and transactional rows in the adapter.
2. Fuse native point lookup with owned/copy reads. Preserve absence predicates,
   authoritative versions, visibility, read-your-writes and ownership. A native
   read failure must not override an existing transaction-local write.
3. Keep engine tests separate from transaction tests. Run both component suites,
   native dependency/source audits, strict Clippy and relevant runtime tests in
   the development container. Add regressions for fused reads, including failure
   handling and concurrent updates. Run sanitizers for the changed native ABI.
4. Fold generic ABI/allocator/RCU support into the Masstree engine accounting.
   Update the book, ASCII diagram and agents.md. Record qualification and actual
   LOC changes; reclassification alone is not a code reduction.

No throughput claim follows from reducing FFI calls. Performance benchmarking
remains a separate manual/weekly task.

# RocksDB Rust wrapper fixes

This is the published `rocksdb` 0.25.0 crate, upstream commit
`e4aac69f55021e619566b6ca5902665e0ea2af4e`. Its Apache 2.0 license and upstream
sources are retained. The native `librocksdb-sys` dependency still comes from
the registry at 0.19.0+11.8.1.
The published crate archive has SHA-256
`d8d90add70d1d420ee487bce4a1449880a8d147451c6051b2ee5f8354553dcbf`.

The first change is in `DBCommon::list_cf` in `src/db.rs`.
RocksDB's C API allocates the returned list even when listing fails, including
a zero-length allocation. Upstream's `ffi_try!` returns the error before
destroying that list. The patch destroys the list first, then converts and frees
the error string through the existing upstream helper. The success path and
public API of that operation are unchanged.

The timestamp comparator in `src/comparator.rs` and `src/db_options.rs`
requires thread-safe callbacks and borrows the callback state through shared
references. Reads and background compactions can compare keys concurrently
using the same object. Constructing a mutable Rust reference in each callback
would violate exclusivity. Empty slices with a null C data pointer become
`&[]` before comparison. The plain comparator API is unchanged. The
`sto-rocksdb` test
`dynamic_timestamped_families_support_concurrent_readers_and_compaction`
exercises these callbacks in dynamic and default families across reopen,
concurrent reads, bounded iteration and compaction.

`FlushOptions` and `CompactOptions` expose the C API's `allow_write_stall`.
Mako uses this to avoid waiting for a predicted write stall before a
flush while holding a row lock. Both defaults and native write limits
are unchanged.

Mako's workspace, standalone sharding and standalone Raft manifests select this
copy through `[patch.crates-io]`. This keeps ownership code in the upstream
wrapper. `mako-rocksdb-store` still forbids unsafe code. Remove the override when
an upstream release includes both fixes and these bindings. This directory
is external dependency code, excluded from Mako component LOC.

Regression coverage includes repeated invalid column-family listings in the
byte-store component and `open_options_and_schema_mismatches_fail_explicitly`
under ASan with leak detection enabled. The latter exposed the one-byte leak.

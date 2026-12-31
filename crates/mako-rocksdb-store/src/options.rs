//! Shared by the row, journal and migration metadata adapters.

/// This immutable DB option covers the WAL, MANIFEST and SST writers for
/// every column family. On btrfs a truncated reservation can pin the entire
/// extent until deletion and prevent filesystem compression.
pub(crate) fn database() -> Result<rocksdb::Options, rocksdb::Error> {
    rocksdb::Options::default().get_options_from_string("allow_fallocate=false")
}

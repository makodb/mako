#!/usr/bin/env bash
# Use the exact 11.8.1 headers and static archive selected for the adapter.
set -euo pipefail
: "${ROCKSDB_SRC_DIR:?path to the pinned RocksDB source directory}"
: "${ROCKSDB_LIB_DIR:?path to the pinned librocksdb.a directory}"
here="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
"${CXX:-c++}" -std=c++20 -Wall -Wextra -Werror -I"$ROCKSDB_SRC_DIR/include" \
    "$here/checkpoint_test.cc" "$here/../checkpoint.cc" \
    "$ROCKSDB_LIB_DIR/librocksdb.a" -lz -llz4 -lzstd -lsnappy -lbz2 -lpthread -ldl \
    -o "$work/checkpoint_test"
"$work/checkpoint_test" "$work"

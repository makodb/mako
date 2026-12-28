#!/usr/bin/env bash
# Build out of tree against the same headers and static archive as the Rust DB.
set -euo pipefail
: "${ROCKSDB_SRC_DIR:?Set to the pinned librocksdb-sys rocksdb source directory}"
: "${ROCKSDB_LIB_DIR:?Set to the directory containing its librocksdb.a}"
: "${AWS_SDK_ROOT:?Set to the AWS C++ SDK prefix}"
cd "$(dirname "$0")/.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export work CXX="${CXX:-g++}"
compile_adapter_source() {
    "$CXX" -std=c++20 -O0 -fPIC -DNDEBUG -DROCKSDB_PLATFORM_POSIX \
        -DROCKSDB_LIB_IO_POSIX -DOS_LINUX -DUSE_AWS -I. -Iinclude \
        -I"$ROCKSDB_SRC_DIR/include" -I"$ROCKSDB_SRC_DIR" \
        -I"$AWS_SDK_ROOT/include" -c "$1" -o "$work/${1//\//_}.o"
}
export -f compile_adapter_source
(cat sources.txt; echo tests/probe.cc) | xargs -P "${JOBS:-4}" -n1 \
    bash -c 'compile_adapter_source "$1"' _
"$CXX" -Wl,--strip-debug "$work"/*.o "$ROCKSDB_LIB_DIR/librocksdb.a" \
    -L"$AWS_SDK_ROOT/lib" -Wl,-rpath-link,"$AWS_SDK_ROOT/lib" \
    -laws-cpp-sdk-transfer -laws-cpp-sdk-s3 -laws-cpp-sdk-core -laws-crt-cpp \
    -lz -llz4 -lzstd -lsnappy -lbz2 -lpthread -ldl -o "$work/probe"
export LD_LIBRARY_PATH="$AWS_SDK_ROOT/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
# Check a linked executable, not just an archive or compile-only result.
nm -C --defined-only "$work/probe" > "$work/definitions"
test "$(grep -c ' T rocksdb::GetRocksVersionAsString.*(bool)$' "$work/definitions")" = 1
ldd "$work/probe" > "$work/dependencies"
if grep -E 'librocksdb|not found' "$work/dependencies"; then
    echo "Unexpected RocksDB dependency or missing shared library" >&2
    exit 1
fi
echo "PASS single static RocksDB engine"
python3 tests/emulator.py "$work/probe"

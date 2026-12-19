#!/usr/bin/env bash
# Run MongoDB compatibility work in the repository's Rust/RocksDB build image.
set -euo pipefail
checkout=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
engine=${MAKO_CONTAINER_ENGINE:-docker}
image=${MAKO_DOCKER_IMAGE:-mako-build:ubuntu24}
target=${MAKO_MONGODB_TARGET_DIR:-$checkout/target-docker/mongodb}
cargo_cache=${MAKO_MONGODB_CARGO_HOME:-$checkout/.cargo-docker}
common_git=$(git -C "$checkout" rev-parse --path-format=absolute --git-common-dir)
mkdir -p "$target" "$cargo_cache"
mounts=(-v "$checkout:$checkout" -v "$target:/mako-target" -v "$cargo_cache:/mako-cargo")
if [ -n "${MAKO_MONGODB_FAST_TARGET_DIR:-}" ]; then
  mkdir -p "$MAKO_MONGODB_FAST_TARGET_DIR"
  fast_target=$(cd "$MAKO_MONGODB_FAST_TARGET_DIR" && pwd -P)
  mounts+=(-v "$fast_target:/mako-fast" -e MAKO_MONGODB_FAST_TARGET_DIR=/mako-fast)
fi
case "$common_git" in
  "$checkout"/*) ;;
  *) mounts+=(-v "$common_git:$common_git:ro") ;;
esac
if [ "$#" -eq 0 ]; then
  set -- bash scripts/test_mongodb.sh
fi
exec "$engine" run --rm "${mounts[@]}" -w "$checkout" \
  -e CARGO_HOME=/mako-cargo -e CARGO_TARGET_DIR=/mako-target \
  -e CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-8}" \
  "$image" bash scripts/mongodb_in_container.sh "$@"

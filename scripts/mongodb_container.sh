#!/usr/bin/env bash
# Run MongoDB compatibility work in the repository's Rust/RocksDB build image.
set -euo pipefail
checkout=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
engine=${MAKO_CONTAINER_ENGINE:-docker}
image=${MAKO_DOCKER_IMAGE:-mako-build:ubuntu24}
target=${MAKO_MONGODB_TARGET_DIR:-$checkout/target-docker/mongodb}
cargo_cache=${MAKO_MONGODB_CARGO_HOME:-$checkout/.cargo-docker}
fast_target=${MAKO_MONGODB_FAST_TARGET_DIR:-}
limits=()
if [[ -n ${MAKO_MONGODB_PIDS_LIMIT:-} ]]; then
  if [[ ! $MAKO_MONGODB_PIDS_LIMIT =~ ^[1-9][0-9]*$ ]]; then
    echo "MAKO_MONGODB_PIDS_LIMIT must be a positive integer" >&2
    exit 2
  fi
  limits+=("--pids-limit=$MAKO_MONGODB_PIDS_LIMIT")
fi
mkdir -p "$target" "$cargo_cache"
mounts=(-v "$cargo_cache:/mako-cargo")
if [ "${1:-}" = --staged ]; then
  shift
  # Freeze the index before starting a long run.
  tree=$(git -C "$checkout" write-tree)
  snapshot=$(mktemp -d "${TMPDIR:-/tmp}/mako-mongodb.XXXXXXXX")
  trap 'rm -rf -- "$snapshot"' EXIT
  printf 'Testing staged tree %s\n' "$tree" >&2
  if [[ "${1:-}" == bash && "${2:-}" == scripts/test_mongodb.sh &&
        ( ( "${3:-}" == run && "${4:-}" == mongodb ) ||
          "${3:-}" == driver-model || "${3:-}" == reference-report || "${3:-}" == dns-discovery ) ]]; then
    # Include the harness's Python port allocator and optional Rust
    # observer. No Mako server sources or submodules are needed.
    git -C "$checkout" archive "$tree" -- scripts/mongodb_in_container.sh scripts/test_mongodb.sh \
      crates/mako-test-ports/mako_test_ports.py spec/mongodb/8.0 \
      tests/mongodb/contract tests/mongodb/reference.json | tar -xf - -C "$snapshot"
  else
    git -C "$checkout" archive "$tree" -- crates scripts spec/mongodb tests/mongodb third-party \
      src/cluster src/deptran/raft src/srpc | tar -xf - -C "$snapshot"
    lion=src/srpc/third-party/lion
    revision=$(git -C "$checkout" rev-parse "$tree:$lion")
    git -C "$checkout/$lion" archive "$revision" | tar -xf - -C "$snapshot/$lion"
  fi
  # Keep the binary and Cargo fingerprints separate from ongoing edits.
  # Share toolchains and verified inputs. Keep the staged build isolated.
  mkdir -p "$target/staged"
  mounts+=(-v "$snapshot:$checkout:ro" -v "$target/staged:/mako-target"
           -e PYTHONDONTWRITEBYTECODE=1 -e "MAKO_MONGODB_SOURCE_REVISION=tree-$tree")
  for shared in mongo-tools mongo-native mongodb-spec; do
    mkdir -p "$target/$shared"
    mounts+=(-v "$target/$shared:/mako-target/$shared")
  done
  if [ -n "$fast_target" ]; then
    fast_target=$fast_target/staged
  fi
else
  mounts+=(-v "$checkout:$checkout" -v "$target:/mako-target")
  # A full worktree scan is much cheaper before crossing the container
  # mount, particularly for submodules on a network filesystem. Preserve
  # the same Git revision and dirty marker for the production binary.
  if [[ "${1:-}" == bash && "${2:-}" == scripts/test_mongodb.sh &&
        ( "${3:-}" == native || "${3:-}" == commit-boundaries ||
          ( "${3:-}" == run && "${4:-}" == durable ) ) ]]; then
    revision=$(git -C "$checkout" rev-parse HEAD)
    if ! changes=$(git --no-optional-locks -C "$checkout" status --porcelain --untracked-files=normal); then
      revision+=-unverified
    elif [ -n "$changes" ]; then
      revision+=-dirty
    fi
    mounts+=(-e "MAKO_MONGODB_SOURCE_REVISION=$revision")
  fi
  common_git=$(git -C "$checkout" rev-parse --path-format=absolute --git-common-dir)
  case "$common_git" in
    "$checkout"/*) ;;
    *) mounts+=(-v "$common_git:$common_git:ro") ;;
  esac
fi
if [[ "${1:-}" == bash && "${2:-}" == scripts/test_mongodb.sh && "${3:-}" == dns-discovery ]]; then
  # The published records and database ports exist only in this
  # container. All required inputs must already be in the local cache.
  resolver=${snapshot:-$checkout}/tests/mongodb/contract/dns-resolv.conf
  mounts+=(--network=none -v "$resolver:/etc/resolv.conf:ro")
fi
if [ -n "$fast_target" ]; then
  mkdir -p "$fast_target"
  fast_target=$(cd "$fast_target" && pwd -P)
  mounts+=(-v "$fast_target:/mako-fast" -e MAKO_MONGODB_FAST_TARGET_DIR=/mako-fast)
fi
if [ "$#" -eq 0 ]; then
  set -- bash scripts/test_mongodb.sh
fi
command=("$engine" run --rm "${limits[@]}" "${mounts[@]}" -w "$checkout" \
  -e CARGO_HOME=/mako-cargo -e CARGO_TARGET_DIR=/mako-target \
  -e CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-8}" \
  "$image" bash scripts/mongodb_in_container.sh "$@")
if [ -n "${snapshot:-}" ]; then
  # Return to this shell to clean up the temporary directory.
  "${command[@]}"
else
  exec "${command[@]}"
fi

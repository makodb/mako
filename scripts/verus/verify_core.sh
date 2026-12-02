#!/usr/bin/env bash
# Compatibility entry point for the complete Raft proof gate. It reconstructs
# and verifies the pinned specification; no unchecked export cache is imported.
# Options are those of scripts/raft_membership_proof.py (--bootstrap, --cpus,
# --timeout, --spec-repo). Proof logs are kept under BUILD_DIR/raft-membership.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
args=()
if [[ -n "${GLR:-}" ]]; then args+=(--spec-repo "$GLR"); fi
exec python3 "$repo_root/scripts/raft_membership_proof.py" "${args[@]}" "$@"

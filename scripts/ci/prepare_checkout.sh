#!/usr/bin/env bash
# Checkout's temporary Git configuration does not persist for container steps.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
git config --global --add safe.directory "$root"
git -C "$root" rev-parse --verify HEAD
python3 "$root/scripts/ci/check_test_inventory.py"

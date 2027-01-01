#!/usr/bin/env bash
set -euo pipefail
if [[ "${1:-}" == bash && "${2:-}" == scripts/test_mongodb.sh ]]; then
  case "${3:-check}" in
    native|commit-boundaries|units|regressions) ;;
    run) [[ "${4:-}" == mongodb ]] && exec "$@" ;;
    *) exec "$@" ;;
  esac
fi
python3 tests/mongodb/native.py
python3 tests/mongodb/icu_native.py
native="$CARGO_TARGET_DIR/mongo-native"
export PKG_CONFIG_PATH="$native/pcre2-install/lib/pkgconfig:$native/icu-install/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
# Let pcre2-sys find our static library via pkg-config. Its STATIC=1 setting
# instead builds a bundled PCRE2 version with different syntax and limits.
export PCRE2_SYS_STATIC=0
exec "$@"

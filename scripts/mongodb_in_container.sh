#!/usr/bin/env bash
set -euo pipefail
python3 tests/mongodb/native.py
export PKG_CONFIG_PATH="$CARGO_TARGET_DIR/mongo-native/pcre2-install/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
# Let pcre2-sys find our static library via pkg-config. Its STATIC=1 setting
# instead builds a bundled PCRE2 version with different syntax and limits.
export PCRE2_SYS_STATIC=0
exec "$@"
